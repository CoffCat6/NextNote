//! 文件持久化（计划书 M1：自动保存与崩溃恢复属 app 层）。
//!
//! * **原子写盘**：写同目录临时文件 → fsync → rename 覆盖，任何一步
//!   失败都不会破坏原文件
//! * **崩溃恢复快照**：每个标签一份 JSON（`recovery/tab-<id>.json`），
//!   编辑时同步写、保存成功后删；启动时若存在即提示恢复（多标签互不覆盖）
//! * **最近文件**：每行一个路径，新在前，去重后截断到 10 条
//! * **搜索历史**：查找替换 ↑/↓ 循环用，跨会话保留
//! * **会话**：已打开文件、光标 / 滚动位置与窗口几何
//!
//! 公开函数作用于用户缓存目录（[`cache_dir`]，Linux 为
//! `$XDG_CACHE_HOME/nextnote`）；`*_in` 变体接受显式目录供测试使用。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

/// 旧版单文件恢复快照（兼容读取，下次清空时删除）。
const RECOVERY_FILE: &str = "recovery.txt";
/// 多标签恢复快照目录。
const RECOVERY_DIR: &str = "recovery";
/// 最近文件列表文件名。
const RECENTS_FILE: &str = "recent.txt";
/// 搜索历史文件名（JSON 数组，新在后）。
const SEARCH_HISTORY_FILE: &str = "search_history.json";
/// 会话持久化文件名。
const SESSION_FILE: &str = "session.json";
/// 最近文件条目上限。
const RECENTS_CAP: usize = 10;
/// 搜索历史条目上限。
const SEARCH_HISTORY_CAP: usize = 50;
/// 默认窗口宽度（px）。
const DEFAULT_WINDOW_WIDTH: f32 = 960.0;
/// 默认窗口高度（px）。
const DEFAULT_WINDOW_HEIGHT: f32 = 600.0;

// ---------------------------------------------------------------------------
// 原子写盘
// ---------------------------------------------------------------------------

/// 原子写盘：临时文件 → fsync → rename 覆盖，任何一步失败都不会破坏原文件。
/// 全部落盘（文件 / 快照 / 会话 / 最近文件 / 搜索历史）与 settings 均走本入口。
///
/// 不负责创建父目录：目录不存在时返回 Err（各调用方按需先 `create_dir_all`）。
pub fn save_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    atomic_write_bytes(path, content.as_bytes())
}

/// 原子写字节（文档按原编码写盘用：内容不是 UTF-8 字符串）。
pub fn save_atomic_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    atomic_write_bytes(path, bytes)
}

/// 原子写字节（本 crate 落盘收敛点）。
/// Windows 上 rename 可能因杀毒 / 索引器占用目标句柄而短暂失败，
/// 按方案做退避重试（50/200/800ms）；Unix 保持直接 rename。
pub(crate) fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let stem = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "nextnote".into());
    let tmp = parent.join(format!(".{stem}.nextnote-tmp"));
    {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    rename_over(&tmp, path)
}

/// rename 覆盖目标；Windows 分支带共享冲突退避重试（最多 3 次）。
fn rename_over(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        let mut last_err = None;
        for delay_ms in [50u64, 200, 800] {
            match fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(err) => {
                    last_err = Some(err);
                    std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                }
            }
        }
        Err(last_err.unwrap_or_else(|| std::io::Error::other("rename 失败")))
    }
    #[cfg(not(target_os = "windows"))]
    {
        fs::rename(from, to)
    }
}

// ---------------------------------------------------------------------------
// 崩溃恢复快照（每个标签一份，多标签下互不覆盖）
// ---------------------------------------------------------------------------

/// 一份恢复快照（对应一个标签）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RecoveryDoc {
    /// 标签在写入会话里的稳定 id（决定快照文件名）。
    pub id: u64,
    /// 快照对应的原文件路径（未命名文件为 None）。
    pub path: Option<PathBuf>,
    pub content: String,
    /// 写入时间（Unix 秒），加载时新的在前。
    pub saved_at: u64,
    /// 快照写入时的编码 id（`EncodingId::id`）；旧快照为 None。
    pub encoding: Option<String>,
    /// 快照写入时的换行风格 id（`LineEnding::id`）；旧快照为 None。
    pub eol: Option<String>,
}

impl RecoveryDoc {
    /// 展示名：文件名；未命名为「未命名」。
    pub fn display_name(&self) -> String {
        self.path
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "未命名".to_string())
    }
}

/// 用户缓存目录（委托 nn-platform 的平台约定，Linux 为 `$XDG_CACHE_HOME/nextnote`）。
///
/// 真实窗口自测会把缓存目录重定向到临时目录（见 [`override_cache_dir`]），
/// 避免污染用户的会话 / 最近文件 / 恢复快照。
pub fn cache_dir() -> PathBuf {
    CACHE_DIR_OVERRIDE
        .get()
        .cloned()
        .unwrap_or_else(nn_platform::cache_dir)
}

static CACHE_DIR_OVERRIDE: OnceLock<PathBuf> = OnceLock::new();

/// 把本进程的缓存目录重定向到 `dir`（仅首次调用生效）。
pub fn override_cache_dir(dir: PathBuf) -> bool {
    CACHE_DIR_OVERRIDE.set(dir).is_ok()
}

/// 写一个标签的快照（覆盖同 id 的旧快照）。
pub fn write_recovery_doc(
    id: u64,
    doc_path: Option<&Path>,
    content: &str,
    encoding: Option<&str>,
    eol: Option<&str>,
) -> std::io::Result<()> {
    write_recovery_doc_in(&cache_dir(), id, doc_path, content, encoding, eol)
}

/// 读取全部恢复快照（新的在前）；没有时返回空列表。
pub fn load_recovery_docs() -> Vec<RecoveryDoc> {
    load_recovery_docs_in(&cache_dir())
}

/// 删除一个标签的快照（保存成功后调用）。
pub fn clear_recovery_doc(id: u64) {
    clear_recovery_doc_in(&cache_dir(), id);
}

/// 删除所有快照（用户选择「丢弃」或「全部恢复」后调用）。
pub fn clear_all_recovery() {
    clear_all_recovery_in(&cache_dir());
}

/// 是否存在待处理的恢复快照。
pub fn has_recovery() -> bool {
    has_recovery_in(&cache_dir())
}

fn has_recovery_in(cache: &Path) -> bool {
    !load_recovery_docs_in(cache).is_empty()
}

fn write_recovery_doc_in(
    cache: &Path,
    id: u64,
    doc_path: Option<&Path>,
    content: &str,
    encoding: Option<&str>,
    eol: Option<&str>,
) -> std::io::Result<()> {
    let dir = recovery_dir_in(cache);
    fs::create_dir_all(&dir)?;
    let doc = RecoveryDoc {
        id,
        path: doc_path.map(Path::to_path_buf),
        content: content.to_string(),
        encoding: encoding.map(str::to_string),
        eol: eol.map(str::to_string),
        saved_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
    };
    let json = serde_json::to_vec(&doc).map_err(std::io::Error::other)?;
    atomic_write_bytes(&dir.join(recovery_file_name(id)), &json)
}

fn load_recovery_docs_in(cache: &Path) -> Vec<RecoveryDoc> {
    let mut docs = Vec::new();
    if let Ok(entries) = fs::read_dir(recovery_dir_in(cache)) {
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue; // 损坏 / 无权限：跳过这一份，不影响其它标签
            };
            let Ok(doc) = serde_json::from_str::<RecoveryDoc>(&text) else {
                continue;
            };
            docs.push(doc);
        }
    }
    if let Some(legacy) = load_legacy_recovery(cache) {
        docs.push(legacy);
    }
    // 新的在前；同一秒内按 id 兜底，保证顺序稳定
    docs.sort_by(|a, b| b.saved_at.cmp(&a.saved_at).then(b.id.cmp(&a.id)));
    docs
}

/// 旧版单文件快照（`recovery.txt`：首行路径 + 正文）：读一次并纳入恢复列表。
fn load_legacy_recovery(cache: &Path) -> Option<RecoveryDoc> {
    let path = cache.join(RECOVERY_FILE);
    let text = fs::read_to_string(&path).ok()?;
    let (meta, content) = text.split_once('\n')?;
    let saved_at = fs::metadata(&path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Some(RecoveryDoc {
        id: 0,
        path: (!meta.is_empty()).then(|| PathBuf::from(meta)),
        content: content.to_string(),
        saved_at,
        encoding: None,
        eol: None,
    })
}

fn recovery_dir_in(cache: &Path) -> PathBuf {
    cache.join(RECOVERY_DIR)
}

fn recovery_file_name(id: u64) -> String {
    format!("tab-{id}.json")
}

fn clear_recovery_doc_in(cache: &Path, id: u64) {
    let _ = fs::remove_file(recovery_dir_in(cache).join(recovery_file_name(id)));
}

fn clear_all_recovery_in(cache: &Path) {
    // recovery/ 目录只存放本应用的快照（含原子写的临时文件），整体清掉即可
    if let Ok(entries) = fs::read_dir(recovery_dir_in(cache)) {
        for entry in entries.filter_map(Result::ok) {
            let _ = fs::remove_file(entry.path());
        }
    }
    let _ = fs::remove_file(cache.join(RECOVERY_FILE));
}

// ---------------------------------------------------------------------------
// 文件戳（外部修改检测）
// ---------------------------------------------------------------------------

/// 文件的可比较指纹：修改时间 + 长度。
///
/// 只用于「是否发生外部修改」的快速判断，不读取文件内容；同长度且同一
/// 时间戳（极少数粗粒度文件系统）可能漏检，后续轮询若时间戳变化仍会发现。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    mtime: Option<std::time::SystemTime>,
    len: u64,
}

impl FileStamp {
    /// 读取文件戳；文件不存在 / 无权限时返回 None。
    pub fn read(path: &Path) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        Some(Self {
            mtime: meta.modified().ok(),
            len: meta.len(),
        })
    }

    pub fn same(self, other: FileStamp) -> bool {
        self.len == other.len && self.mtime == other.mtime
    }
}

// ---------------------------------------------------------------------------
// 最近文件
// ---------------------------------------------------------------------------

/// 记录一次打开 / 保存（去重置顶，截断到上限）。
pub fn push_recent(path: &Path) -> std::io::Result<()> {
    push_recent_in(&cache_dir(), path)
}

/// 读取最近文件列表（新在前）。
pub fn load_recents() -> Vec<PathBuf> {
    load_recents_in(&cache_dir())
}

/// 清空最近文件持久化记录。
pub fn clear_recents() {
    clear_recents_in(&cache_dir());
}

fn push_recent_in(dir: &Path, path: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let mut recents = load_recents_in(dir);
    let key = nn_platform::normalize_path_key(path);
    // 大小写不敏感文件系统（Windows / macOS）上同文件不同写法视为同一路径
    recents.retain(|p| nn_platform::normalize_path_key(p) != key);
    recents.insert(0, path.to_path_buf());
    recents.truncate(RECENTS_CAP);
    let mut payload = String::new();
    for p in &recents {
        payload.push_str(&p.to_string_lossy());
        payload.push('\n');
    }
    atomic_write_bytes(&dir.join(RECENTS_FILE), payload.as_bytes())
}

fn load_recents_in(dir: &Path) -> Vec<PathBuf> {
    fs::read_to_string(dir.join(RECENTS_FILE))
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.is_empty())
        .map(PathBuf::from)
        .collect()
}

fn clear_recents_in(dir: &Path) {
    let _ = fs::remove_file(dir.join(RECENTS_FILE));
}

// ---------------------------------------------------------------------------
// 搜索历史（查找替换 ↑/↓ 循环，跨会话保留）
// ---------------------------------------------------------------------------

/// 追加一条查询到搜索历史（去重后置尾、截断到上限）。
pub fn push_search_history(query: &str) -> std::io::Result<()> {
    push_search_history_in(&cache_dir(), query)
}

/// 读取搜索历史（旧在前，供 ↑ 循环从最新往回翻）。
pub fn load_search_history() -> Vec<String> {
    load_search_history_in(&cache_dir())
}

fn push_search_history_in(dir: &Path, query: &str) -> std::io::Result<()> {
    let mut history = load_search_history_in(dir);
    history.retain(|q| q != query);
    history.push(query.to_string());
    if history.len() > SEARCH_HISTORY_CAP {
        let drop = history.len() - SEARCH_HISTORY_CAP;
        history.drain(0..drop);
    }
    fs::create_dir_all(dir)?;
    let json = serde_json::to_string(&history).map_err(|e| std::io::Error::other(e.to_string()))?;
    atomic_write_bytes(&dir.join(SEARCH_HISTORY_FILE), json.as_bytes())
}

fn load_search_history_in(dir: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(dir.join(SEARCH_HISTORY_FILE)) else {
        return Vec::new();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// 会话恢复（已打开文件 + 光标 / 滚动 + 窗口几何）
// ---------------------------------------------------------------------------

/// 窗口几何（px）：宽、高与可选的左上角坐标。
///
/// 窗口最大化 / 最小化或由系统摆放时不记录坐标（`None`），恢复时交给
/// 系统决定位置。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowState {
    pub width: f32,
    pub height: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<f32>,
}

impl Default for WindowState {
    /// 默认窗口 960×600，位置由系统摆放。
    fn default() -> Self {
        Self {
            width: DEFAULT_WINDOW_WIDTH,
            height: DEFAULT_WINDOW_HEIGHT,
            x: None,
            y: None,
        }
    }
}

impl WindowState {
    /// 校验并返回合法的窗口宽高与可选左上角坐标。
    ///
    /// * 宽高：非有限值（NaN / 无穷，文件被手改或旧版本写入脏数据）回退
    ///   默认尺寸，否则钳到 [600, 3840] × [400, 2400]
    /// * 坐标：x、y 必须成对且有限，并落在 -100..=7680 / -100..=4320 之内
    ///   （容忍略负的多显示器偏移）；换过显示器后残留的窗外坐标整体丢弃，
    ///   防止窗口开在屏幕外不可见
    pub fn sanitized_window_geometry(&self) -> (f32, f32, Option<(f32, f32)>) {
        let w = if self.width.is_finite() {
            self.width.clamp(600.0, 3840.0)
        } else {
            DEFAULT_WINDOW_WIDTH
        };
        let h = if self.height.is_finite() {
            self.height.clamp(400.0, 2400.0)
        } else {
            DEFAULT_WINDOW_HEIGHT
        };
        let origin = match (self.x, self.y) {
            (Some(x), Some(y))
                if x.is_finite()
                    && y.is_finite()
                    && (-100.0..=7680.0).contains(&x)
                    && (-100.0..=4320.0).contains(&y) =>
            {
                Some((x, y))
            }
            _ => None,
        };
        (w, h, origin)
    }
}

/// 标签视图快照：路径（未命名为 None）+ 0 起的 `(光标行, 光标列, 首个可见行)`。
pub type TabView = (Option<PathBuf>, (usize, usize, usize));

/// 单个标签的会话快照（只记录已关联路径的标签；未命名标签不进会话）。
///
/// 行 / 列均 0 起（`Cursor` 侧 1 起，转换在 app 层完成）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TabSession {
    pub path: PathBuf,
    pub cursor_line: usize,
    pub cursor_col: usize,
    pub scroll_line: usize,
    /// 该标签是否固定（旧会话文件无此字段时按未固定处理）。
    #[serde(default, skip_serializing_if = "is_false")]
    pub pinned: bool,
    /// 行级书签（0 起逻辑行；旧会话文件无此字段时为空）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bookmarks: Vec<usize>,
}

impl Default for TabSession {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            cursor_line: 0,
            cursor_col: 0,
            scroll_line: 0,
            pinned: false,
            bookmarks: Vec::new(),
        }
    }
}

/// 会话快照（原子写入 `$XDG_CACHE_HOME/nextnote/session.json`）。
///
/// 记录"下次启动回到哪里"：打开了哪些文件、活动文件及其光标 / 滚动位置、
/// 窗口几何。文件里缺字段按默认值补全、未知字段忽略（`#[serde(default)]`），
/// 结构演进不要求清缓存。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SessionState {
    /// 已打开文件（顺序即标签顺序；与 `tabs` 冗余，供旧版本 / 手动排查读取）。
    pub open_paths: Vec<PathBuf>,
    /// 多标签快照（顺序即标签顺序）；旧版本文件没有该字段时为空。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tabs: Vec<TabSession>,
    /// 活动标签索引（0 起，对应 `tabs` / `open_paths`）。
    #[serde(skip_serializing_if = "is_zero")]
    pub active_index: usize,
    /// 活动文件。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_path: Option<PathBuf>,
    /// 活动文件的光标行（0 起始）。
    pub cursor_line: usize,
    /// 活动文件的光标列（0 起始）。
    pub cursor_col: usize,
    /// 活动文件的首个可见行（0 起始）。
    pub scroll_line: usize,
    /// 窗口几何；从未记录时为 None。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowState>,
    /// 侧边栏是否展开（旧文件缺字段时默认展开）。
    #[serde(default = "default_sidebar_open")]
    pub sidebar_open: bool,
    /// 侧边栏的工作区根目录（旧文件为 None）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<PathBuf>,
    /// 用户是否主动关闭了文件夹（区分「关闭」与「旧会话未记录」）。
    #[serde(default)]
    pub workspace_closed: bool,
    /// 侧边栏宽度（像素，旧文件为 None，由侧栏钳制到允许范围）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidebar_width: Option<f32>,
    /// 右侧 Git 面板是否展开（默认收起）。
    #[serde(default)]
    pub git_panel_open: bool,
}

fn default_sidebar_open() -> bool {
    true
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

/// serde 布尔默认值：跳过 `false` 字段，让旧会话文件保持一致形状。
fn is_false(value: &bool) -> bool {
    !*value
}

impl SessionState {
    /// 校验后的窗口几何；未记录窗口状态时即默认窗口（960×600，位置由系统摆放）。
    pub fn sanitized_window_geometry(&self) -> (f32, f32, Option<(f32, f32)>) {
        match self.window {
            Some(window) => window.sanitized_window_geometry(),
            None => WindowState::default().sanitized_window_geometry(),
        }
    }

    /// 由标签快照构建会话（`views` 顺序即标签顺序，值为 0 起的
    /// `(光标行, 光标列, 首个可见行)`）。
    ///
    /// 未命名标签不落会话；活动索引映射到"保留后"的已命名标签上——活动标签
    /// 没有路径时落到它之前最近的已命名标签（都没有则落到第一个）。
    pub fn from_open_tabs(views: &[TabView], active: usize, pinned: &[bool]) -> Self {
        let mut open_paths = Vec::new();
        let mut tabs = Vec::new();
        let mut active_index = 0;
        for (index, (path, (cursor_line, cursor_col, scroll_line))) in views.iter().enumerate() {
            let pinned = pinned.get(index).copied().unwrap_or(false);
            let Some(path) = path else {
                continue;
            };
            if index <= active {
                active_index = tabs.len();
            }
            open_paths.push(path.clone());
            tabs.push(TabSession {
                path: path.clone(),
                cursor_line: *cursor_line,
                cursor_col: *cursor_col,
                scroll_line: *scroll_line,
                pinned,
                bookmarks: Vec::new(),
            });
        }
        if active_index >= tabs.len() {
            active_index = tabs.len().saturating_sub(1);
        }
        let (active_path, view) = tabs
            .get(active_index)
            .map(|tab| {
                (
                    Some(tab.path.clone()),
                    (tab.cursor_line, tab.cursor_col, tab.scroll_line),
                )
            })
            .unwrap_or((None, (0, 0, 0)));
        Self {
            open_paths,
            tabs,
            active_index,
            active_path,
            cursor_line: view.0,
            cursor_col: view.1,
            scroll_line: view.2,
            window: None,
            sidebar_open: default_sidebar_open(),
            workspace_root: None,
            workspace_closed: false,
            sidebar_width: None,
            git_panel_open: false,
        }
    }

    /// 活动标签索引；兼容没有 `tabs` 的旧文件（按 `active_path` 在
    /// `open_paths` 里的位置）。
    pub fn active_tab_index(&self) -> usize {
        if !self.tabs.is_empty() {
            return self.active_index;
        }
        self.active_path
            .as_ref()
            .and_then(|active| self.open_paths.iter().position(|path| path == active))
            .unwrap_or(0)
    }

    /// 会话 → (路径, 视图位置)。优先多标签字段，旧文件回退到 `open_paths`。
    pub fn restore_entries(&self) -> Vec<(PathBuf, (usize, usize, usize))> {
        if !self.tabs.is_empty() {
            return self
                .tabs
                .iter()
                .map(|tab| {
                    (
                        tab.path.clone(),
                        (tab.cursor_line, tab.cursor_col, tab.scroll_line),
                    )
                })
                .collect();
        }
        self.open_paths
            .iter()
            .map(|path| {
                let view = if self.active_path.as_deref() == Some(path.as_path()) {
                    (self.cursor_line, self.cursor_col, self.scroll_line)
                } else {
                    (0, 0, 0)
                };
                (path.clone(), view)
            })
            .collect()
    }

    /// 与 [`Self::restore_entries`] 逐项对齐的固定标记；旧文件一律视为未固定。
    pub fn restore_pinned(&self) -> Vec<bool> {
        if !self.tabs.is_empty() {
            return self.tabs.iter().map(|tab| tab.pinned).collect();
        }
        vec![false; self.open_paths.len()]
    }
}

/// 原子保存当前会话到缓存目录。
pub fn save_session(session: &SessionState) -> std::io::Result<()> {
    save_session_in(&cache_dir(), session)
}

/// 读取上次会话快照；缺失或损坏返回 None。
pub fn load_session() -> Option<SessionState> {
    load_session_in(&cache_dir())
}

fn save_session_in(dir: &Path, session: &SessionState) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let json = serde_json::to_string_pretty(session)?;
    atomic_write_bytes(&dir.join(SESSION_FILE), json.as_bytes())
}

fn load_session_in(dir: &Path) -> Option<SessionState> {
    let text = fs::read_to_string(dir.join(SESSION_FILE)).ok()?;
    serde_json::from_str(&text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nextnote-storage-test-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 断言目录里没有原子写留下的临时文件。
    fn assert_no_tmp_files(dir: &Path) {
        let leftovers: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("nextnote-tmp"))
            .collect();
        assert!(leftovers.is_empty(), "临时文件残留：{leftovers:?}");
    }

    // --- 原子写盘 ---

    #[test]
    fn atomic_save_writes_content_and_leaves_no_tmp() {
        let dir = temp_dir("atomic");
        let target = dir.join("笔记.txt");
        save_atomic(&target, "第一行\n\n正文").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "第一行\n\n正文");
        // 覆盖写 + 无临时文件残留
        save_atomic(&target, "更新后").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "更新后");
        assert_no_tmp_files(&dir);
    }

    #[test]
    fn atomic_save_missing_parent_dir_is_error_not_panic() {
        let dir = temp_dir("atomic-no-parent");
        let target = dir.join("missing").join("a.txt");
        // 父目录不存在：返回 Err，不悄悄建目录、不留半成品
        assert!(save_atomic(&target, "内容").is_err());
        assert!(!dir.join("missing").exists());
    }

    // --- 崩溃恢复快照 ---

    #[test]
    fn recovery_roundtrip_multiple_documents() {
        let dir = temp_dir("recovery-multi");
        // 两个标签先后写：互不覆盖
        write_recovery_doc_in(
            &dir,
            1,
            Some(Path::new("/home/zy/笔记.txt")),
            "内容甲",
            Some("gbk"),
            Some("crlf"),
        )
        .unwrap();
        write_recovery_doc_in(&dir, 2, None, "\n首行为空的内容", None, None).unwrap();
        let docs = load_recovery_docs_in(&dir);
        assert_eq!(docs.len(), 2, "两个标签的快照都应保留");
        // 新的在前（同一秒内按 id 兜底），且内容完整
        assert_eq!(docs[0].id, 2);
        assert_eq!(docs[0].path, None);
        assert_eq!(docs[0].content, "\n首行为空的内容");
        assert_eq!(docs[0].display_name(), "未命名");
        assert_eq!(docs[1].id, 1);
        assert_eq!(docs[1].path, Some(PathBuf::from("/home/zy/笔记.txt")));
        assert_eq!(docs[1].display_name(), "笔记.txt");
        // 编码 / 换行随快照保存，供恢复时保真
        assert_eq!(docs[1].encoding.as_deref(), Some("gbk"));
        assert_eq!(docs[1].eol.as_deref(), Some("crlf"));
        assert_eq!(docs[0].encoding, None);

        // 同 id 重写 = 覆盖，不产生第二份
        write_recovery_doc_in(
            &dir,
            1,
            Some(Path::new("/tmp/b.rs")),
            "fn main() {\n}\n",
            None,
            None,
        )
        .unwrap();
        let docs = load_recovery_docs_in(&dir);
        assert_eq!(docs.len(), 2);
        let b = docs.iter().find(|doc| doc.id == 1).unwrap();
        assert_eq!(b.content, "fn main() {\n}\n");
        assert_eq!(b.path, Some(PathBuf::from("/tmp/b.rs")));
    }

    #[test]
    fn recovery_clear_single_and_all() {
        let dir = temp_dir("recovery-clear");
        write_recovery_doc_in(&dir, 1, Some(Path::new("/tmp/a")), "a", None, None).unwrap();
        write_recovery_doc_in(&dir, 2, None, "b", None, None).unwrap();
        clear_recovery_doc_in(&dir, 1);
        let docs = load_recovery_docs_in(&dir);
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].id, 2);

        clear_all_recovery_in(&dir);
        assert!(load_recovery_docs_in(&dir).is_empty());
        // 重复清除、清理不存在的目录都安全
        clear_all_recovery_in(&dir);
        assert!(!has_recovery_in(&dir));
        // 目录里不留临时文件
        let leftovers: Vec<_> = fs::read_dir(dir.join(RECOVERY_DIR))
            .map(|entries| entries.filter_map(Result::ok).collect())
            .unwrap_or_default();
        assert!(leftovers.is_empty(), "残留：{leftovers:?}");
    }

    #[test]
    fn recovery_reads_legacy_single_file_and_clears_it() {
        let dir = temp_dir("recovery-legacy");
        fs::write(dir.join(RECOVERY_FILE), "/tmp/old.md\n旧版内容\n第二行").unwrap();
        let docs = load_recovery_docs_in(&dir);
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].id, 0);
        assert_eq!(docs[0].path, Some(PathBuf::from("/tmp/old.md")));
        assert_eq!(docs[0].content, "旧版内容\n第二行");
        clear_all_recovery_in(&dir);
        assert!(load_recovery_docs_in(&dir).is_empty());
        assert!(!dir.join(RECOVERY_FILE).exists());
    }

    #[test]
    fn recovery_skips_corrupt_snapshot_but_keeps_others() {
        let dir = temp_dir("recovery-corrupt");
        write_recovery_doc_in(&dir, 1, Some(Path::new("/tmp/good")), "good", None, None).unwrap();
        fs::write(dir.join(RECOVERY_DIR).join("tab-2.json"), "{ 不是 json").unwrap();
        fs::write(dir.join(RECOVERY_DIR).join("notes.txt"), "无关文件").unwrap();
        let docs = load_recovery_docs_in(&dir);
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].id, 1);
        // 缺字段的旧 JSON 也能读（全部字段有默认值）
        fs::write(
            dir.join(RECOVERY_DIR).join("tab-3.json"),
            r#"{"content":"仅正文"}"#,
        )
        .unwrap();
        let docs = load_recovery_docs_in(&dir);
        assert_eq!(docs.len(), 2);
        let minimal = docs.iter().find(|doc| doc.content == "仅正文").unwrap();
        assert_eq!(minimal.encoding, None, "旧快照缺字段按 None 处理");
        assert_eq!(minimal.eol, None);
    }

    #[test]
    fn recovery_missing_dir_is_empty() {
        let dir = temp_dir("recovery-missing");
        assert!(load_recovery_docs_in(&dir).is_empty());
        assert!(!has_recovery_in(&dir));
    }

    // --- 最近文件 ---

    #[test]
    fn file_stamp_detects_missing_and_modified_files() {
        let dir = temp_dir("stamp");
        let path = dir.join("note.txt");
        assert!(FileStamp::read(&path).is_none(), "不存在时无指纹");
        fs::write(&path, "first").unwrap();
        let first = FileStamp::read(&path).unwrap();
        assert!(first.same(first));
        // 长度变化必然被视为已修改
        fs::write(&path, "second content").unwrap();
        let second = FileStamp::read(&path).unwrap();
        assert!(!first.same(second));
        assert!(second.same(FileStamp::read(&path).unwrap()));
    }

    #[test]
    fn recents_dedup_and_cap() {
        let dir = temp_dir("recents");
        for i in 0..12 {
            push_recent_in(&dir, &PathBuf::from(format!("/tmp/文档{i}.txt"))).unwrap();
        }
        push_recent_in(&dir, Path::new("/tmp/文档3.txt")).unwrap(); // 去重置顶
        let recents = load_recents_in(&dir);
        assert_eq!(recents.len(), 10);
        assert_eq!(recents[0], PathBuf::from("/tmp/文档3.txt"));
        assert_eq!(recents[1], PathBuf::from("/tmp/文档11.txt"));
        assert_eq!(recents.last().unwrap(), &PathBuf::from("/tmp/文档2.txt"));
        assert!(
            dir.join("recent.txt").is_file(),
            "落盘文件名应为 recent.txt"
        );

        // 大小写不敏感文件系统（Windows / macOS）上同文件的不同大小写写法也去重
        if cfg!(any(target_os = "windows", target_os = "macos")) {
            push_recent_in(&dir, Path::new("/TMP/文档3.TXT")).unwrap();
            let recents = load_recents_in(&dir);
            assert_eq!(recents.len(), 10, "大小写变体不应新增条目");
            assert_eq!(recents[0], PathBuf::from("/TMP/文档3.TXT"));
        }

        clear_recents_in(&dir);
        assert!(load_recents_in(&dir).is_empty());
        clear_recents_in(&dir); // 重复清空安全
    }

    #[test]
    fn recents_missing_returns_empty() {
        let dir = temp_dir("recents-missing");
        assert!(load_recents_in(&dir).is_empty());
    }

    // --- 搜索历史 ---

    #[test]
    fn search_history_dedup_and_cap() {
        let dir = temp_dir("search-history");
        assert!(load_search_history_in(&dir).is_empty(), "缺失时为空");

        for i in 0..(SEARCH_HISTORY_CAP + 5) {
            push_search_history_in(&dir, &format!("查询{i}")).unwrap();
        }
        // 新在后；超出上限时丢弃最旧的
        let history = load_search_history_in(&dir);
        assert_eq!(history.len(), SEARCH_HISTORY_CAP);
        assert_eq!(history.first().map(String::as_str), Some("查询5"));
        assert_eq!(history.last().map(String::as_str), Some("查询54"));

        // 重复查询：移除旧位置后置尾（最近使用优先），总数不超上限
        push_search_history_in(&dir, "查询5").unwrap();
        let history = load_search_history_in(&dir);
        assert_eq!(history.len(), SEARCH_HISTORY_CAP);
        assert_eq!(history.first().map(String::as_str), Some("查询6"));
        assert_eq!(history.last().map(String::as_str), Some("查询5"));
    }

    #[test]
    fn search_history_corrupt_file_falls_back_to_empty_and_recovers() {
        let dir = temp_dir("search-history-corrupt");
        fs::write(dir.join(SEARCH_HISTORY_FILE), "{ broken").unwrap();
        assert!(load_search_history_in(&dir).is_empty());
        // 下一次写入即恢复为合法 JSON
        push_search_history_in(&dir, "恢复").unwrap();
        assert_eq!(load_search_history_in(&dir), vec!["恢复".to_string()]);
    }

    // --- 会话 ---

    #[test]
    fn legacy_session_without_workspace_closed_defaults_false() {
        let session: SessionState = serde_json::from_str(r#"{"open_paths":[]}"#).unwrap();
        assert!(!session.workspace_closed, "旧会话缺字段应默认「未关闭」");
        assert!(session.workspace_root.is_none());
    }

    #[test]
    fn session_roundtrip_and_sanitized_geometry() {
        let dir = temp_dir("session");
        let state = SessionState {
            open_paths: vec![PathBuf::from("/tmp/a.txt"), PathBuf::from("/tmp/b.rs")],
            tabs: vec![],
            active_index: 0,
            active_path: Some(PathBuf::from("/tmp/b.rs")),
            cursor_line: 42,
            cursor_col: 7,
            scroll_line: 39,
            window: Some(WindowState {
                width: 1280.0,
                height: 800.0,
                x: Some(100.0),
                y: Some(60.0),
            }),
            sidebar_open: true,
            workspace_root: None,
            workspace_closed: false,
            sidebar_width: None,
            git_panel_open: false,
        };
        save_session_in(&dir, &state).unwrap();
        let loaded = load_session_in(&dir).unwrap();
        assert_eq!(loaded, state);
        assert_eq!(
            loaded.sanitized_window_geometry(),
            (1280.0, 800.0, Some((100.0, 60.0)))
        );
        assert_no_tmp_files(&dir);
    }

    #[test]
    fn window_geometry_clamps_sizes_and_drops_offscreen_origin() {
        // (输入, 期望的 (宽, 高, 左上角))
        let cases = vec![
            // 正常值原样保留
            (
                WindowState {
                    width: 1280.0,
                    height: 800.0,
                    x: Some(100.0),
                    y: Some(60.0),
                },
                (1280.0, 800.0, Some((100.0, 60.0))),
            ),
            // 过小 / 过大钳到上下限
            (
                WindowState {
                    width: 50.0,
                    height: 99999.0,
                    ..Default::default()
                },
                (600.0, 2400.0, None),
            ),
            (
                WindowState {
                    width: 99999.0,
                    height: 100.0,
                    ..Default::default()
                },
                (3840.0, 400.0, None),
            ),
            // NaN / 无穷：回退默认尺寸，而不是把非有限值交给窗口系统
            (
                WindowState {
                    width: f32::NAN,
                    height: f32::NAN,
                    ..Default::default()
                },
                (960.0, 600.0, None),
            ),
            (
                WindowState {
                    width: f32::INFINITY,
                    height: f32::NEG_INFINITY,
                    ..Default::default()
                },
                (960.0, 600.0, None),
            ),
            // 越界坐标（换过显示器后残留的旧坐标）整体丢弃，交给系统摆放
            (
                WindowState {
                    x: Some(-5000.0),
                    y: Some(50.0),
                    ..Default::default()
                },
                (960.0, 600.0, None),
            ),
            (
                WindowState {
                    x: Some(100.0),
                    y: Some(5000.0),
                    ..Default::default()
                },
                (960.0, 600.0, None),
            ),
            (
                WindowState {
                    x: Some(7690.0),
                    y: Some(0.0),
                    ..Default::default()
                },
                (960.0, 600.0, None),
            ),
            // 坐标只记录了一半 / 含非有限值：同样丢弃
            (
                WindowState {
                    x: Some(100.0),
                    y: None,
                    ..Default::default()
                },
                (960.0, 600.0, None),
            ),
            (
                WindowState {
                    x: Some(f32::NAN),
                    y: Some(0.0),
                    ..Default::default()
                },
                (960.0, 600.0, None),
            ),
            // 边界值（略负的坐标对应用多显示器偏移）保留
            (
                WindowState {
                    x: Some(-100.0),
                    y: Some(4320.0),
                    ..Default::default()
                },
                (960.0, 600.0, Some((-100.0, 4320.0))),
            ),
        ];
        for (window, expected) in cases {
            assert_eq!(
                window.sanitized_window_geometry(),
                expected,
                "输入：{window:?}"
            );
        }
    }

    #[test]
    fn session_without_window_uses_default_geometry_and_omits_none_fields() {
        let dir = temp_dir("session-default");
        let state = SessionState::default();
        assert_eq!(state.sanitized_window_geometry(), (960.0, 600.0, None));

        save_session_in(&dir, &state).unwrap();
        let raw = fs::read_to_string(dir.join(SESSION_FILE)).unwrap();
        // None / 空字段不落盘，读回仍等价
        assert!(!raw.contains("\"window\""), "window=None 不应写出：{raw}");
        assert!(
            !raw.contains("\"active_path\""),
            "active_path=None 不应写出：{raw}"
        );
        assert!(!raw.contains("\"tabs\""), "空标签列表不应写出：{raw}");
        assert!(
            !raw.contains("\"active_index\""),
            "active_index=0 不应写出：{raw}"
        );
        assert_eq!(load_session_in(&dir), Some(state));
    }

    #[test]
    fn session_roundtrips_multiple_tabs_and_active_index() {
        let dir = temp_dir("session-tabs");
        let a = PathBuf::from("/tmp/一.md");
        let b = PathBuf::from("/tmp/二.rs");
        let state = SessionState {
            open_paths: vec![a.clone(), b.clone()],
            tabs: vec![
                TabSession {
                    path: a.clone(),
                    cursor_line: 7,
                    cursor_col: 2,
                    scroll_line: 5,
                    ..Default::default()
                },
                TabSession {
                    path: b.clone(),
                    cursor_line: 0,
                    cursor_col: 0,
                    scroll_line: 0,
                    ..Default::default()
                },
            ],
            active_index: 1,
            active_path: Some(b.clone()),
            cursor_line: 0,
            cursor_col: 0,
            scroll_line: 0,
            window: Some(WindowState {
                width: 1280.0,
                height: 800.0,
                x: None,
                y: None,
            }),
            sidebar_open: true,
            workspace_root: Some(PathBuf::from("/tmp/项目")),
            workspace_closed: false,
            sidebar_width: Some(312.0),
            git_panel_open: true,
        };
        save_session_in(&dir, &state).unwrap();
        let raw = fs::read_to_string(dir.join(SESSION_FILE)).unwrap();
        assert!(raw.contains("\"active_index\": 1"), "{raw}");
        assert_eq!(load_session_in(&dir), Some(state));
    }

    #[test]
    fn session_tolerates_partial_and_unknown_fields() {
        let dir = temp_dir("session-partial");
        // 旧版 / 精简文件：缺字段按默认值补全，未知字段（如已废弃的侧栏）忽略
        fs::write(
            dir.join(SESSION_FILE),
            r#"{"open_paths":["/tmp/only.txt"],"cursor_line":3,"sidebar_open":true}"#,
        )
        .unwrap();
        let loaded = load_session_in(&dir).unwrap();
        assert_eq!(
            loaded,
            SessionState {
                open_paths: vec![PathBuf::from("/tmp/only.txt")],
                cursor_line: 3,
                sidebar_open: true,
                ..Default::default()
            }
        );

        // 只有窗口坐标片段：缺失的宽高取默认尺寸
        fs::write(dir.join(SESSION_FILE), r#"{"window":{"x":10.0,"y":20.0}}"#).unwrap();
        let loaded = load_session_in(&dir).unwrap();
        assert_eq!(
            loaded.sanitized_window_geometry(),
            (960.0, 600.0, Some((10.0, 20.0)))
        );
    }

    #[test]
    fn session_missing_or_corrupt_returns_none() {
        let dir = temp_dir("session-corrupt");
        assert!(load_session_in(&dir).is_none(), "缺失");
        fs::write(dir.join(SESSION_FILE), "{ 不是 json").unwrap();
        assert!(load_session_in(&dir).is_none(), "损坏");
        fs::write(dir.join(SESSION_FILE), "").unwrap();
        assert!(load_session_in(&dir).is_none(), "空文件");
        // 字段类型不符同样视为损坏
        fs::write(dir.join(SESSION_FILE), r#"{"open_paths":"not-a-list"}"#).unwrap();
        assert!(load_session_in(&dir).is_none(), "类型不符");
    }

    // --- 多标签会话映射 ---

    #[allow(clippy::type_complexity)]
    fn views(items: &[(Option<&str>, (usize, usize, usize))]) -> Vec<TabView> {
        items
            .iter()
            .map(|(path, view)| (path.map(PathBuf::from), *view))
            .collect()
    }

    #[test]
    fn session_from_tabs_keeps_order_and_maps_active_index() {
        let state = SessionState::from_open_tabs(
            &views(&[
                (Some("/tmp/a.md"), (1, 2, 3)),
                (Some("/tmp/b.rs"), (4, 5, 6)),
            ]),
            1,
            &[],
        );
        assert_eq!(
            state.open_paths,
            vec![PathBuf::from("/tmp/a.md"), PathBuf::from("/tmp/b.rs")]
        );
        assert_eq!(state.active_index, 1);
        assert_eq!(state.active_path, Some(PathBuf::from("/tmp/b.rs")));
        assert_eq!(
            (state.cursor_line, state.cursor_col, state.scroll_line),
            (4, 5, 6)
        );
        assert_eq!(state.tabs[1].cursor_line, 4);
        assert_eq!(state.restore_entries().len(), 2);
    }

    #[test]
    fn session_from_tabs_drops_unsaved_tabs_and_keeps_nearest_active() {
        // 活动标签是未命名的第 2 个 → 恢复到它之前最近的已命名标签（索引 0）
        let state = SessionState::from_open_tabs(
            &views(&[
                (Some("/tmp/a.md"), (0, 0, 0)),
                (None, (9, 9, 9)),
                (Some("/tmp/c.md"), (1, 1, 1)),
            ]),
            1,
            &[],
        );
        assert_eq!(state.tabs.len(), 2, "未命名标签不落会话");
        assert_eq!(state.active_index, 0);
        // 活动标签没有路径 → 恢复时落在它之前最近的已命名标签
        assert_eq!(state.active_path, Some(PathBuf::from("/tmp/a.md")));
        // 未命名标签的视图位置不混进活动字段
        assert_eq!((state.cursor_line, state.cursor_col), (0, 0));
    }

    #[test]
    fn session_from_tabs_without_paths_is_empty() {
        let state = SessionState::from_open_tabs(&views(&[(None, (1, 2, 3))]), 0, &[]);
        assert!(state.tabs.is_empty());
        assert!(state.open_paths.is_empty());
        assert_eq!(state.active_index, 0);
        assert_eq!(state.restore_entries(), vec![]);
    }

    #[test]
    fn legacy_session_restore_entries_use_open_paths_and_active_path() {
        let state = SessionState {
            open_paths: vec![PathBuf::from("/tmp/a"), PathBuf::from("/tmp/b")],
            active_path: Some(PathBuf::from("/tmp/b")),
            cursor_line: 7,
            cursor_col: 3,
            scroll_line: 5,
            ..Default::default()
        };
        assert_eq!(state.active_tab_index(), 1);
        assert_eq!(
            state.restore_entries(),
            vec![
                (PathBuf::from("/tmp/a"), (0, 0, 0)),
                (PathBuf::from("/tmp/b"), (7, 3, 5)),
            ]
        );
        // 现代格式优先
        let modern = SessionState::from_open_tabs(&views(&[(Some("/tmp/x"), (1, 1, 1))]), 0, &[]);
        assert_eq!(modern.active_tab_index(), 0);
        assert_eq!(
            modern.restore_entries(),
            vec![(PathBuf::from("/tmp/x"), (1, 1, 1))]
        );
    }

    #[test]
    fn session_roundtrip_keeps_pinned_flags() {
        let views = views(&[
            (Some("/tmp/pinned.rs"), (0, 0, 0)),
            (Some("/tmp/plain.rs"), (1, 1, 1)),
        ]);
        let state = SessionState::from_open_tabs(&views, 0, &[true, false]);
        assert!(state.tabs[0].pinned);
        assert!(!state.tabs[1].pinned);
        // 恢复侧与 entries 逐项对齐
        assert_eq!(state.restore_pinned(), vec![true, false]);
        assert_eq!(state.restore_entries().len(), 2);
    }

    #[test]
    fn legacy_session_without_pinned_field_restores_unpinned() {
        // 旧会话 JSON 没有 pinned 字段：应回退为未固定，不 panic
        let json = r#"{
            "open_paths": ["/tmp/a.rs", "/tmp/b.rs"],
            "cursor_line": 0, "cursor_col": 0, "scroll_line": 0
        }"#;
        let state: SessionState = serde_json::from_str(json).expect("旧会话应能解析");
        assert_eq!(state.restore_pinned(), vec![false, false]);
    }
}
