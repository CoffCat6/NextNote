//! 设置持久化（计划书 M1：设置窗口——字体、主题、编辑器行为）。
//!
//! 设置以 JSON 存于 `nn_platform::config_dir()/settings.json`（Linux 为
//! `~/.config/nextnote/settings.json`）：
//!
//! * **容错**：文件缺失 / 损坏 / 字段类型变更时回退默认值；损坏原文先
//!   备份为 `settings.bak` 再回退，不静默丢弃用户痕迹
//! * **兼容**：字段全部带 `#[serde(default)]`（容器级：缺字段取
//!   [`Settings::default`] 的对应值，而非字段类型的零值）；未知字段忽略
//! * **版本迁移链**：`version` 低于 [`SETTINGS_VERSION`] 时在读取中升级并
//!   回写；没有 `version` 字段的文件视为 v1。未来破坏性变更在 `load_in`
//!   的迁移链里按版本挂函数
//! * **原子写**：经 [`crate::storage::save_atomic`]，写到一半崩溃不损坏原文件
//!
//! AI 相关设置属 P2，届时在 [`Settings`] 上加字段即可（框架不用动）。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 设置文件名。
const SETTINGS_FILE: &str = "settings.json";
/// 损坏文件的备份扩展名（`settings.bak`）。
const BACKUP_EXT: &str = "bak";

/// 当前设置结构版本。字段新增默认向后兼容，不需要升版本；
/// 破坏性变更（改字段语义 / 类型）时在此 +1，并在 `load_in` 挂迁移函数。
///
/// 版本号从 2 起步（沿用 nextmd 的迁移链约定）：没有 `version` 字段的
/// 文件一律视为 v1，读取时自动补戳并回写。
pub const SETTINGS_VERSION: u32 = 2;

/// 反序列化默认：旧格式文件无 version 字段，视为 v1
/// （当前版本新写出的文件总是显式带版本号）。
fn default_settings_version() -> u32 {
    1
}

/// 旧配置缺少该键时的默认值（新增开关默认开启，如当前行高亮）。
fn default_true() -> bool {
    true
}

/// 用户设置：主题 / 字体 / 缩进 / 编辑器行为。
///
/// 纯数据：只负责"存得住、读得回、文件损坏时留得住备份"；读取后由
/// [`Settings::sanitize`] 钳制明显非法的数值，UI 侧再按控件范围约束输入。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 暗色主题 id（见 `nn_ui::theme` 的主题表）。
    pub theme_id_dark: String,
    /// 亮色主题 id（见 `nn_ui::theme` 的主题表）。
    pub theme_id_light: String,
    /// 主题模式：`system` / `light` / `dark`。
    pub theme_mode: String,
    /// 编辑器字体族（缺字体时由渲染回退链兜底）。
    pub font_family: String,
    /// 字号（px）。
    pub font_size: f32,
    /// 行高（px，绝对值而非倍率；默认 14px 字号配 21px 行高）。
    pub line_height: f32,
    /// Tab 宽度（列数）。
    pub tab_width: usize,
    /// Tab 键插入空格（false = 插入制表符）。
    pub insert_spaces: bool,
    /// 显示行号列。
    pub show_line_numbers: bool,
    /// 自动换行。
    pub word_wrap: bool,
    /// 软换行悬挂缩进：折行的续行按该行前导缩进右移对齐。
    pub wrap_hanging_indent: bool,
    /// 显示空白字符（空格点、Tab 箭头）。
    pub show_whitespace: bool,
    /// 行尾空白标记（行末多余的空格 / Tab 下加红线）。
    pub show_trailing_whitespace: bool,
    /// 长行标尺：在指定列画一条竖参考线。
    pub show_ruler: bool,
    /// 长行标尺所在列（1–500）。
    pub ruler_column: usize,
    /// 当前行高亮（光标所在逻辑行整行淡染）。默认开；旧配置缺该键时回退为 true。
    #[serde(default = "default_true")]
    pub show_current_line: bool,
    /// Minimap（右侧缩略图）。默认关：占用横向空间，按需开启。
    #[serde(default)]
    pub show_minimap: bool,
    /// 字体连字（`calt` OpenType 特性）开关。
    pub font_ligatures: bool,
    /// 光标是否闪烁（关闭后光标常亮）。默认开；旧配置缺该键时回退为 true。
    #[serde(default = "default_true")]
    pub cursor_blink: bool,
    /// 字体回退链（主字体缺字时依次尝试；空 = 不启用显式回退）。
    pub font_fallbacks: Vec<String>,
    /// 自动保存防抖毫秒（0 = 关闭）。
    pub autosave_delay_ms: u64,
    /// 启动时是否恢复上次会话。
    pub restore_session: bool,
    /// 界面语言：`zh` / `en`。旧配置缺该键时回退 `zh`。
    pub language: String,
    /// 保存时自动修剪行尾空白（不改变全局默认，仅在写盘前处理当前文档）。
    pub trim_trailing_whitespace_on_save: bool,
    /// 设置结构版本（迁移链依据；缺失视为 v1 旧格式）。
    #[serde(default = "default_settings_version")]
    pub version: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme_id_dark: "tokyo-night".into(),
            theme_id_light: "crisp-paper".into(),
            theme_mode: "system".into(),
            font_family: "Maple Mono NF CN".into(),
            font_size: 14.0,
            line_height: 21.0,
            tab_width: 4,
            insert_spaces: true,
            show_line_numbers: true,
            word_wrap: false,
            wrap_hanging_indent: true,
            show_whitespace: false,
            show_trailing_whitespace: false,
            show_ruler: false,
            ruler_column: 80,
            show_current_line: true,
            show_minimap: false,
            font_ligatures: true,
            cursor_blink: true,
            font_fallbacks: Vec::new(),
            autosave_delay_ms: 800,
            restore_session: true,
            language: "zh".into(),
            trim_trailing_whitespace_on_save: false,
            version: SETTINGS_VERSION,
        }
    }
}

impl Settings {
    /// 设置文件路径（`config_dir/settings.json`）。
    pub fn path() -> PathBuf {
        settings_file(&nn_platform::config_dir())
    }

    /// 读取设置；文件缺失 / 损坏回退默认，旧版本文件在读取中迁移并回写。
    pub fn load() -> Settings {
        load_in(&nn_platform::config_dir())
    }

    /// 原子保存设置。
    pub fn save(&self) -> io::Result<()> {
        save_in(&nn_platform::config_dir(), self)
    }

    /// 自动保存防抖间隔；`0` 表示关闭自动保存（返回 `None`）。
    pub fn autosave_delay(&self) -> Option<std::time::Duration> {
        (self.autosave_delay_ms > 0)
            .then(|| std::time::Duration::from_millis(self.autosave_delay_ms))
    }

    /// 钳制明显非法的数值（手改 settings.json / 旧版本残留）。
    ///
    /// 只处理会直接影响渲染的属性；主题 id 不校验（未知 id 由渲染层回退）。
    pub fn sanitize(&mut self) {
        if !self.font_size.is_finite() {
            self.font_size = Settings::default().font_size;
        }
        self.font_size = self.font_size.clamp(8.0, 48.0);
        if !self.line_height.is_finite() {
            self.line_height = Settings::default().line_height;
        }
        self.line_height = self.line_height.clamp(self.font_size + 2.0, 64.0);
        self.tab_width = self.tab_width.clamp(1, 8);
        self.ruler_column = self.ruler_column.clamp(1, 500);
        self.font_fallbacks.retain(|font| !font.trim().is_empty());
        self.autosave_delay_ms = self.autosave_delay_ms.min(60_000);
        if !matches!(self.theme_mode.as_str(), "system" | "light" | "dark") {
            self.theme_mode = "system".into();
        }
        if self.font_family.trim().is_empty() {
            self.font_family = Settings::default().font_family;
        }
        if !matches!(self.language.as_str(), "zh" | "en") {
            self.language = "zh".into();
        }
    }
}

fn settings_file(dir: &Path) -> PathBuf {
    dir.join(SETTINGS_FILE)
}

/// 读取 `dir/settings.json`。永不失败、永不 panic：
/// 读不到或读不懂就返回默认值（损坏时先备份原文）。
fn load_in(dir: &Path) -> Settings {
    let path = settings_file(dir);
    let raw = fs::read_to_string(&path).ok();
    let parsed = raw
        .as_deref()
        .and_then(|text| serde_json::from_str::<Settings>(text).ok());
    let mut settings = match (parsed, raw.as_deref()) {
        (Some(s), _) => s,
        // 解析失败（损坏 / 字段类型变更）：备份原文后回退默认，不再静默丢弃用户痕迹
        (None, Some(text)) if !text.trim().is_empty() => {
            let _ = fs::write(path.with_extension(BACKUP_EXT), text);
            Settings::default()
        }
        // 文件缺失或为空
        _ => Settings::default(),
    };

    // 版本迁移链：低于当前版本时补版本号并回写
    // （未来破坏性变更在此按版本号依次挂迁移函数）
    if settings.version < SETTINGS_VERSION {
        settings.version = SETTINGS_VERSION;
        let _ = save_in(dir, &settings);
    }
    settings.sanitize();

    settings
}

/// 原子写入 `dir/settings.json`（目录不存在时自动创建）。
fn save_in(dir: &Path, settings: &Settings) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let json = serde_json::to_string_pretty(settings)?;
    crate::storage::save_atomic(&settings_file(dir), &json)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nextnote-settings-test-{tag}-{}",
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

    #[test]
    fn default_values_match_product_spec() {
        let s = Settings::default();
        assert_eq!(s.theme_id_dark, "tokyo-night");
        assert_eq!(s.theme_id_light, "crisp-paper");
        assert_eq!(s.theme_mode, "system");
        assert_eq!(s.font_family, "Maple Mono NF CN");
        assert_eq!(s.font_size, 14.0);
        assert_eq!(s.line_height, 21.0);
        assert_eq!(s.tab_width, 4);
        assert!(s.insert_spaces);
        assert!(s.show_line_numbers);
        assert!(!s.word_wrap);
        assert!(s.wrap_hanging_indent);
        assert!(!s.show_whitespace);
        assert!(!s.show_trailing_whitespace);
        assert!(!s.show_ruler);
        assert_eq!(s.ruler_column, 80);
        assert!(s.font_ligatures);
        assert!(s.cursor_blink);
        assert!(s.font_fallbacks.is_empty());
        assert_eq!(s.autosave_delay_ms, 800);
        assert!(s.restore_session);
        assert!(!s.trim_trailing_whitespace_on_save);
        assert_eq!(s.version, SETTINGS_VERSION);
    }

    #[test]
    fn sanitize_falls_back_language_to_zh() {
        let mut s = Settings {
            language: "fr".into(),
            ..Settings::default()
        };
        s.sanitize();
        assert_eq!(s.language, "zh");
        s.language = "en".into();
        s.sanitize();
        assert_eq!(s.language, "en");
    }

    #[test]
    fn sanitize_clamps_invalid_values() {
        let mut s = Settings {
            font_size: f32::NAN,
            line_height: 1.0,
            tab_width: 0,
            autosave_delay_ms: 999_999,
            theme_mode: "neon".into(),
            font_family: "   ".into(),
            ..Default::default()
        };
        s.sanitize();
        assert_eq!(s.font_size, 14.0);
        assert!(s.line_height >= s.font_size + 2.0);
        assert_eq!(s.tab_width, 1);
        assert_eq!(s.autosave_delay_ms, 60_000);
        assert_eq!(s.theme_mode, "system");
        assert_eq!(s.font_family, "Maple Mono NF CN");

        // 行高必须给字号留出空间，否则文字会互相覆盖
        let mut s = Settings {
            font_size: 30.0,
            line_height: 21.0,
            ..Default::default()
        };
        s.sanitize();
        assert_eq!(s.line_height, 32.0);
    }

    #[test]
    fn autosave_zero_disables_and_positive_maps_to_duration() {
        assert_eq!(
            Settings::default().autosave_delay(),
            Some(std::time::Duration::from_millis(800))
        );
        let off = Settings {
            autosave_delay_ms: 0,
            ..Default::default()
        };
        assert_eq!(off.autosave_delay(), None);
    }

    #[test]
    fn defaults_roundtrip() {
        let dir = temp_dir("roundtrip-default");
        save_in(&dir, &Settings::default()).unwrap();
        assert_eq!(load_in(&dir), Settings::default());
        assert_no_tmp_files(&dir);
    }

    #[test]
    fn customized_settings_roundtrip() {
        let dir = temp_dir("roundtrip-custom");
        // 每个字段都改成非默认值，确保没有一个字段在往返中丢失
        let settings = Settings {
            theme_id_dark: "one-dark".into(),
            theme_id_light: "solarized-light".into(),
            theme_mode: "dark".into(),
            font_family: "JetBrains Mono".into(),
            font_size: 16.5,
            line_height: 24.0,
            tab_width: 2,
            insert_spaces: false,
            show_line_numbers: false,
            word_wrap: true,
            wrap_hanging_indent: false,
            show_whitespace: true,
            show_trailing_whitespace: true,
            show_ruler: true,
            ruler_column: 120,
            font_ligatures: false,
            cursor_blink: false,
            font_fallbacks: vec!["Noto Sans Mono CJK SC".into(), "DejaVu Sans Mono".into()],
            autosave_delay_ms: 0,
            restore_session: false,
            trim_trailing_whitespace_on_save: true,
            ..Default::default()
        };
        save_in(&dir, &settings).unwrap();
        assert_eq!(load_in(&dir), settings);
    }

    #[test]
    fn missing_file_falls_back_to_default_without_writing() {
        let dir = temp_dir("missing");
        assert_eq!(load_in(&dir), Settings::default());
        // 只读不写：首次保存才落盘
        assert!(!dir.join(SETTINGS_FILE).exists());
    }

    #[test]
    fn corrupt_file_backs_up_and_falls_back_to_default() {
        let dir = temp_dir("corrupt");
        let broken = "{ 不是 json !!!";
        fs::write(dir.join(SETTINGS_FILE), broken).unwrap();

        let loaded = load_in(&dir);
        assert_eq!(loaded, Settings::default(), "损坏文件应回退默认");
        // 原文备份保留（用户痕迹不丢）
        assert_eq!(
            fs::read_to_string(dir.join("settings.bak")).unwrap(),
            broken
        );
        // 损坏文件本身原样留在原地，等下一次保存覆盖
        assert_eq!(fs::read_to_string(dir.join(SETTINGS_FILE)).unwrap(), broken);
    }

    #[test]
    fn legacy_file_without_version_gets_stamped() {
        let dir = temp_dir("legacy-version");
        // v1 格式：没有 version 字段
        fs::write(
            dir.join(SETTINGS_FILE),
            r#"{"font_family":"Old Font","font_size":16.0}"#,
        )
        .unwrap();

        let loaded = load_in(&dir);
        assert_eq!(loaded.font_family, "Old Font");
        assert_eq!(loaded.font_size, 16.0);
        assert_eq!(loaded.version, SETTINGS_VERSION, "应补版本戳");
        // 缺失字段按默认值补全
        assert_eq!(loaded.theme_mode, "system");
        assert!(loaded.restore_session);
        // 已回写为带版本的规范 JSON
        let raw = fs::read_to_string(dir.join(SETTINGS_FILE)).unwrap();
        assert!(
            raw.contains(&format!("\"version\": {SETTINGS_VERSION}")),
            "应回写版本化 JSON：{raw}"
        );
        assert!(!dir.join("settings.bak").exists(), "合法旧文件不是损坏文件");
        // 回写后再读应稳定（不再触发迁移）
        assert_eq!(load_in(&dir), loaded);
    }

    #[test]
    fn explicit_old_version_is_upgraded() {
        let dir = temp_dir("explicit-old-version");
        fs::write(dir.join(SETTINGS_FILE), r#"{"version":1,"tab_width":2}"#).unwrap();

        let loaded = load_in(&dir);
        assert_eq!(loaded.tab_width, 2);
        assert_eq!(loaded.version, SETTINGS_VERSION, "显式 v1 同样升级");
        let raw = fs::read_to_string(dir.join(SETTINGS_FILE)).unwrap();
        assert!(
            raw.contains(&format!("\"version\": {SETTINGS_VERSION}")),
            "{raw}"
        );
    }

    #[test]
    fn current_version_file_is_not_rewritten() {
        let dir = temp_dir("current-version");
        let text = format!(r#"{{"version":{SETTINGS_VERSION},"font_family":"Keep"}}"#);
        fs::write(dir.join(SETTINGS_FILE), &text).unwrap();

        let loaded = load_in(&dir);
        assert_eq!(loaded.font_family, "Keep");
        assert_eq!(loaded.version, SETTINGS_VERSION);
        // 已是当前版本：读取不回写，不制造多余磁盘写入
        assert_eq!(
            fs::read_to_string(dir.join(SETTINGS_FILE)).unwrap(),
            text,
            "当前版本的文件不应被重写"
        );
    }

    #[test]
    fn current_version_partial_file_gets_defaults_for_missing_fields() {
        let dir = temp_dir("partial");
        // 字段不全 + 带未知字段（更新的版本写入的）：缺的补默认，未知字段忽略
        let text = format!(
            r#"{{"version":{SETTINGS_VERSION},"font_size":15.0,"some_future_field":true,"theme_id_dark":"nord"}}"#
        );
        fs::write(dir.join(SETTINGS_FILE), &text).unwrap();

        let loaded = load_in(&dir);
        assert_eq!(loaded.font_size, 15.0);
        assert_eq!(loaded.theme_id_dark, "nord");
        assert_eq!(
            loaded,
            Settings {
                font_size: 15.0,
                theme_id_dark: "nord".into(),
                ..Default::default()
            }
        );
    }

    #[test]
    fn wrong_typed_field_is_treated_as_corrupt() {
        let dir = temp_dir("wrong-type");
        // 字段类型对不上（如 tab_width 曾是字符串）：整份文件按损坏处理
        let broken = r#"{"version":2,"tab_width":"four"}"#;
        fs::write(dir.join(SETTINGS_FILE), broken).unwrap();

        assert_eq!(load_in(&dir), Settings::default());
        assert_eq!(
            fs::read_to_string(dir.join("settings.bak")).unwrap(),
            broken
        );
    }

    #[test]
    fn empty_file_falls_back_to_default_without_backup() {
        let dir = temp_dir("empty");
        fs::write(dir.join(SETTINGS_FILE), "  \n\t\n").unwrap();
        assert_eq!(load_in(&dir), Settings::default());
        // 空文件没有可保留的用户内容，不产生备份
        assert!(!dir.join("settings.bak").exists());
    }

    #[test]
    fn save_is_atomic_and_creates_missing_dirs() {
        let dir = temp_dir("save");
        save_in(&dir, &Settings::default()).unwrap();
        assert!(dir.join(SETTINGS_FILE).is_file());
        // 覆盖写
        let dark = Settings {
            theme_mode: "dark".into(),
            ..Default::default()
        };
        save_in(&dir, &dark).unwrap();
        assert_eq!(load_in(&dir), dark);
        assert_no_tmp_files(&dir);

        // 配置目录尚不存在（首次启动）：自动逐级创建
        let nested = dir.join("a").join("b").join("c");
        save_in(&nested, &Settings::default()).unwrap();
        assert!(nested.join(SETTINGS_FILE).is_file());
    }

    #[test]
    fn path_points_into_platform_config_dir() {
        // 只拼路径，不读写真实用户目录
        assert_eq!(
            Settings::path(),
            nn_platform::config_dir().join("settings.json")
        );
    }
}
