//! Git 右侧面板：状态展示与刷新编排（G2 骨架）。
//!
//! UI 只读结果：面板把仓库状态渲染成列表；所有 git 进程调用在
//! `git_client` 的后台线程里，结果经 mpsc + `cx.spawn` 轮询回填。
//! 代次（generation）保证过期结果不会覆盖新一轮刷新。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, ClipboardItem, CursorStyle, ElementId, FontWeight, MouseButton, MouseDownEvent,
    Pixels, Point, ScrollHandle, Subscription, Task, Window, prelude::*, px, rgb,
};
use nn_core::{EncodingId, LineEnding, TextDocument, detect_language};
use nn_ui::text_input::TextInput;
use nn_ui::{CodeEditor, DocumentMeta};

use nn_git::{
    BranchInfo, BranchStatus, DiffFile, FileEntry, LogEntry, MergeState, NumStat, RepoStatus,
    TagInfo, parse_unified_diff,
};

use crate::Root;
use crate::git_client::{CliGitClient, GitBrowser, GitClient, GitWriter, StatusSnapshot};

/// 列表行：分组标题或文件行（纯数据，便于单测）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum GitRow {
    Group(String),
    File {
        /// 绝对路径（porcelain 输出相对于仓库根）。
        abs: PathBuf,
        /// 相对仓库根的展示路径。
        display: String,
        /// rename/copy 的源路径（展示用）。
        orig: Option<String>,
        letter: char,
        staged: bool,
        untracked: bool,
    },
}

/// 面板主视图。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GitView {
    Changes,
    History,
    Stash,
}

/// 底部提示语义（成功 / 失败 / 普通信息），用于配色与自动消退。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FooterKind {
    Info,
    Ok,
    Err,
}

/// 提交详情：作者 / 时间 / 改动文件列表。
pub(super) struct CommitDetailState {
    pub entry: LogEntry,
    pub files: Vec<DiffFile>,
    pub loading: bool,
    pub error: Option<String>,
    pub scroll: ScrollHandle,
}

/// 面板内的只读差异视图。
pub(super) enum DiffKind {
    Worktree,
    Commit,
    CommitFile,
}

pub(super) struct DiffViewState {
    kind: DiffKind,
    title: String,
    paths: Vec<String>,
    staged: bool,
    hash: Option<String>,
    files: Vec<DiffFile>,
    loading: bool,
    error: Option<String>,
    scroll: ScrollHandle,
}

pub(super) struct GitPanelState {
    repo_root: Option<PathBuf>,
    status: Option<RepoStatus>,
    loading: bool,
    error: Option<String>,
    selected: HashSet<usize>,
    /// Shift 范围选择的锚点行（最后一次单选/点选的索引）。
    selection_anchor: Option<usize>,
    /// diff 视图内「暂存所选行」的区间：file_idx, hunk_idx, start_line, end_line。
    selected_lines: Option<(usize, usize, usize, usize)>,
    scroll: ScrollHandle,
    /// 历史列表独立滚动位置（避免与「更改 / 暂存」互相串位）。
    pub(super) history_scroll: ScrollHandle,
    /// 暂存列表独立滚动位置。
    stash_scroll: ScrollHandle,
    /// 请求代次：旧结果 `generation != 当前` 时丢弃。
    generation: u64,
    client: Arc<dyn GitClient>,
    writer: Arc<dyn GitWriter>,
    browser: Arc<dyn GitBrowser>,
    commit_input: Option<gpui::Entity<CodeEditor>>,
    /// 最近一次操作的提示（错误或成功文案）。
    footer: Option<String>,
    /// 提示语义（决定颜色与是否自动消退）。
    footer_kind: FooterKind,
    busy: bool,
    task: Option<Task<()>>,
    /// 浏览类请求各自的轮询任务，互不取消（避免切换视图把加载中的结果丢掉）。
    diff_task: Option<Task<()>>,
    log_task: Option<Task<()>>,
    branches_task: Option<Task<()>>,
    /// 每文件 +N/−M（按相对路径；rename 额外存新路径别名）。
    numstat: HashMap<String, (u32, u32)>,
    pub(super) view: GitView,
    /// 文件历史过滤：Some(路径) 时历史视图只显示该文件的提交（--follow）。
    pub(super) history_path: Option<String>,
    /// 当前打开的差异视图；Some 时列表被替换。
    pub(super) diff: Option<DiffViewState>,
    diff_seq: u64,
    log: Vec<LogEntry>,
    log_loading: bool,
    log_seq: u64,
    branches: Vec<BranchInfo>,
    branches_loaded: bool,
    branches_seq: u64,
    branch_menu: bool,
    branch_input: Option<gpui::Entity<TextInput>>,
    /// 历史过滤输入（懒创建）。
    history_filter: Option<gpui::Entity<TextInput>>,
    /// 历史列表当前选中行（点击 / 键盘）。
    pub(super) history_selected: Option<usize>,
    /// 历史每次拉取条数（「加载更多」递增，上限 500）。
    log_limit: usize,
    /// 提交详情（改动文件列表）。
    pub(super) commit_detail: Option<CommitDetailState>,
    /// 本地标签（分支菜单展开时拉取）。
    tags: Vec<TagInfo>,
    /// stash 列表与加载状态。
    stashes: Vec<nn_git::StashEntry>,
    stashes_loaded: bool,
    stashes_seq: u64,
    stashes_task: Option<Task<()>>,
    /// stash push 是否包含未跟踪文件（-u）。
    stash_include_untracked: bool,
    /// diff 视图是否忽略空白。
    diff_ignore_whitespace: bool,
    /// diff 视图是否自动换行长行（窄栏下比横向滚动更好用）。
    diff_wrap: bool,
    /// 最近一次面板 diff 请求（空白开关重取用）。
    diff_kind: DiffKind,
    diff_title: String,
    diff_paths: Vec<String>,
    diff_staged: bool,
    diff_hash: Option<String>,
    /// 更改列表过滤输入（懒创建）。
    changes_filter: Option<gpui::Entity<TextInput>>,
    /// 过滤框变更订阅（键入时让父视图重绘列表）。
    filter_subs: Vec<Subscription>,
}

impl GitPanelState {
    pub(super) fn new() -> Self {
        Self {
            repo_root: None,
            status: None,
            loading: false,
            error: None,
            selected: HashSet::new(),
            selection_anchor: None,
            selected_lines: None,
            scroll: ScrollHandle::new(),
            history_scroll: ScrollHandle::new(),
            stash_scroll: ScrollHandle::new(),
            generation: 0,
            client: Arc::new(CliGitClient),
            writer: Arc::new(CliGitClient),
            browser: Arc::new(CliGitClient),
            commit_input: None,
            footer: None,
            footer_kind: FooterKind::Info,
            busy: false,
            task: None,
            diff_task: None,
            log_task: None,
            branches_task: None,
            numstat: HashMap::new(),
            view: GitView::Changes,
            history_path: None,
            diff: None,
            diff_seq: 0,
            log: Vec::new(),
            log_loading: false,
            log_seq: 0,
            branches: Vec::new(),
            branches_loaded: false,
            branches_seq: 0,
            branch_menu: false,
            branch_input: None,
            history_filter: None,
            history_selected: None,
            log_limit: 50,
            commit_detail: None,
            tags: Vec::new(),
            stashes: Vec::new(),
            stashes_loaded: false,
            stashes_seq: 0,
            stashes_task: None,
            stash_include_untracked: false,
            diff_ignore_whitespace: false,
            diff_wrap: false,
            diff_kind: DiffKind::Worktree,
            diff_title: String::new(),
            diff_paths: Vec::new(),
            diff_staged: false,
            diff_hash: None,
            changes_filter: None,
            filter_subs: Vec::new(),
        }
    }

    #[cfg(test)]
    pub(super) fn with_client(
        client: Arc<dyn GitClient>,
        writer: Arc<dyn GitWriter>,
        browser: Arc<dyn GitBrowser>,
    ) -> Self {
        let mut state = Self::new();
        state.client = client;
        state.writer = writer;
        state.browser = browser;
        state
    }

    /// 是否还没有状态且不在加载中（切到 Git 分区时需要首次刷新）。
    pub(super) fn needs_refresh(&self) -> bool {
        self.status.is_none() && !self.loading
    }

    /// 接收一次刷新结果；代次过期或已关闭时返回 false（调用方据此不重绘）。
    pub(super) fn accept(
        &mut self,
        generation: u64,
        result: Result<StatusSnapshot, nn_git::GitError>,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        self.loading = false;
        match result {
            Ok(snapshot) => {
                // 条目集合变化（增删/重排）时行索引会指向别的文件，必须清空选中；
                // 仅刷新未变化时保留选中，避免键盘浏览被打断。
                let entries_changed = self
                    .status
                    .as_ref()
                    .is_none_or(|old| old.entries != snapshot.status.entries);
                self.repo_root = Some(snapshot.repo_root);
                self.status = Some(snapshot.status);
                self.error = None;
                if entries_changed {
                    self.selected.clear();
                    self.selection_anchor = None;
                }
            }
            Err(err) => {
                self.repo_root = None;
                self.status = None;
                self.selected.clear();
                self.error = Some(err.to_string());
                tracing::warn!(error = %err, "git 刷新失败");
            }
        }
        true
    }

    /// 合并暂存 / 未暂存的 numstat 到「相对路径 → (+N, −M)」。
    fn apply_numstat(&mut self, staged: &[NumStat], unstaged: &[NumStat]) {
        let mut map: HashMap<String, (u32, u32)> = HashMap::new();
        for stat in staged.iter().chain(unstaged) {
            let (Some(added), Some(removed)) = (stat.added, stat.removed) else {
                continue;
            };
            let raw = stat.path.to_string_lossy().into_owned();
            for key in numstat_keys(&raw) {
                let entry = map.entry(key).or_insert((0, 0));
                entry.0 = entry.0.saturating_add(added);
                entry.1 = entry.1.saturating_add(removed);
            }
        }
        self.numstat = map;
    }

    /// 未提交变更文件数（供活动栏徽章）：一条 entry 算一个文件。
    pub(super) fn change_count(&self) -> usize {
        self.status
            .as_ref()
            .map_or(0, |status| status.entries.len())
    }

    /// 当前分支标签 + ahead/behind 数（供底部状态栏）。
    pub(super) fn branch_info(&self) -> Option<(String, u32, u32)> {
        self.status.as_ref().map(|status| {
            (
                branch_label(&status.branch),
                status.branch.ahead,
                status.branch.behind,
            )
        })
    }
}

/// numstat 的路径键：rename 时同时登记 `old => new` 原文与 `new` 别名。
fn numstat_keys(raw: &str) -> Vec<String> {
    let mut keys = vec![raw.to_string()];
    // git（非 -z）对同目录重命名输出 `dir/{old => new}` 缩写，先展开花括号再兜底。
    if let Some(new) = brace_new_path(raw) {
        keys.push(new);
    } else if let Some((_, new)) = raw.split_once(" => ") {
        keys.push(new.trim().to_string());
    }
    keys
}

/// `dir/{a.rs => b.rs}` → `dir/b.rs`；`{a.rs => b.rs}` → `b.rs`。
fn brace_new_path(raw: &str) -> Option<String> {
    let open = raw.rfind('{')?;
    if !raw[open..].ends_with('}') {
        return None;
    }
    let prefix = &raw[..open];
    let inner = &raw[open + 1..raw.len() - 1];
    let (_, new) = inner.split_once(" => ")?;
    Some(format!("{prefix}{}", new.trim()))
}

/// 面板是否正显示在左侧栏（活动栏 Git 分区）。
pub(super) fn is_visible(root: &Root) -> bool {
    root.sidebar_open && root.sidebar_pane == crate::SidebarPane::Git
}

/// 切到 Git 分区并展开侧栏；已在 Git 分区时再按一次收起侧栏。
/// Git 状态相关监听目录（`.git` 直系 + refs / logs / tags / remotes + 分支子目录）。
///
/// watcher 统一非递归，因此这里显式列出 `refs/tags`、`refs/remotes` 以及
/// `refs/heads` 下的一级子目录，覆盖标签增删、远程 ref 更新与嵌套分支名
/// （如 `feature/x`）的即时刷新；`objects/` 体量大、不做监听。
pub(super) fn watch_dirs(root: &Root) -> Vec<std::path::PathBuf> {
    let Some(repo) = root.git_panel.repo_root.as_ref() else {
        return Vec::new();
    };
    let git = repo.join(".git");
    let mut dirs = vec![
        git.clone(),
        git.join("refs"),
        git.join("refs").join("heads"),
        git.join("refs").join("tags"),
        git.join("refs").join("remotes"),
        git.join("logs"),
    ];
    // refs/heads 下的一级子目录（嵌套分支名）。
    if let Ok(entries) = std::fs::read_dir(git.join("refs").join("heads")) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push(path);
            }
        }
    }
    dirs.into_iter().filter(|path| path.exists()).collect()
}

/// Esc：关闭提交详情 / 从历史回更改 / 从更改把焦点还给编辑器。
pub(super) fn escape(root: &mut Root, window: &mut Window, cx: &mut gpui::Context<Root>) {
    if root.git_commit_menu.is_some() {
        root.git_commit_menu = None;
        cx.notify();
        return;
    }
    if root.git_panel.selected_lines.is_some() {
        root.git_panel.selected_lines = None;
        cx.notify();
        return;
    }
    if root.git_panel.commit_detail.is_some() {
        root.git_panel.commit_detail = None;
    } else if root.git_panel.view == GitView::History {
        set_view(root, GitView::Changes, cx);
    } else {
        root.focus_active(window, cx);
        return;
    }
    cx.notify();
}

/// 主题切换时同步 Git 面板内的输入组件（提交框 / 过滤框 / 分支输入框）。
///
/// 这些实体在创建时捕获当时主题，若不随切换更新，深色主题下会保留浅色（近白）底。
pub(super) fn apply_theme(root: &mut Root, theme: nn_ui::Theme, cx: &mut gpui::Context<Root>) {
    if let Some(editor) = root.git_panel.commit_input.clone() {
        editor.update(cx, |editor, cx| editor.set_theme(theme, cx));
    }
    for input in [
        root.git_panel.history_filter.clone(),
        root.git_panel.changes_filter.clone(),
        root.git_panel.branch_input.clone(),
    ]
    .into_iter()
    .flatten()
    {
        input.update(cx, |input, cx| input.set_theme(theme, cx));
    }
}

pub(super) fn toggle(root: &mut Root, cx: &mut gpui::Context<Root>) {
    if is_visible(root) {
        root.sidebar_open = false;
        root.git_commit_menu = None;
        root.git_stash_menu = None;
        root.git_panel.task = None;
        root.git_panel.diff_task = None;
        root.git_panel.log_task = None;
        root.git_panel.branches_task = None;
        root.git_panel.busy = false;
        root.git_panel.generation = root.git_panel.generation.wrapping_add(1);
    } else {
        root.sidebar_pane = crate::SidebarPane::Git;
        root.sidebar_open = true;
        if root.git_panel.status.is_none() && !root.git_panel.loading {
            refresh(root, cx);
        }
    }
    cx.notify();
}

/// 保存后等场景的惰性刷新。
pub(super) fn refresh_if_open(root: &mut Root, cx: &mut gpui::Context<Root>) {
    if is_visible(root) {
        refresh(root, cx);
    }
}

/// 起后台线程读状态，50ms 轮询回填；新刷新会让旧结果按代次作废。
pub(super) fn refresh(root: &mut Root, cx: &mut gpui::Context<Root>) {
    // 写操作进行中不刷新：否则 refresh 会 bump generation 并复位 busy，
    // 使在途写操作的 accept 失败（提交实际成功但结果静默丢失）。
    if root.git_panel.busy {
        return;
    }
    let Some(start) = root.sidebar.root().map(|path| path.to_path_buf()) else {
        return; // 文件夹已关闭：没有工作区可刷新
    };
    tracing::info!(root = %start.display(), "git 刷新开始");
    let generation = {
        let panel = &mut root.git_panel;
        panel.generation = panel.generation.wrapping_add(1);
        panel.loading = true;
        panel.error = None;
        panel.busy = false;
        panel.generation
    };
    let client = root.git_panel.client.clone();
    let browser = root.git_panel.browser.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let snapshot = client.refresh(&start);
        // 行数统计用工作区根（git 会自行解析到仓库），失败不影响状态展示。
        let staged = browser.numstat(&start, true).unwrap_or_default();
        let unstaged = browser.numstat(&start, false).unwrap_or_default();
        let _ = tx.send((snapshot, staged, unstaged));
    });

    let task = cx.spawn(async move |this, cx| {
        loop {
            match rx.try_recv() {
                Ok((result, staged, unstaged)) => {
                    let _ = this.update(cx, |root, cx| {
                        let panel = &mut root.git_panel;
                        if panel.accept(generation, result) {
                            panel.apply_numstat(&staged, &unstaged);
                            cx.notify();
                        }
                    });
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
            }
        }
    });
    root.git_panel.task = Some(task);
    cx.notify();
}

/// 一次面板写操作。
#[derive(Debug, Clone)]
pub(super) enum GitAction {
    Stage(Vec<String>),
    Unstage(Vec<String>),
    Discard(Vec<String>),
    Commit(String),
    AmendCommit(String),
    SwitchBranch(String),
    CreateBranch(String),
    DeleteBranch(String),
    RenameBranch(String, String),
    CheckoutTag(String),
    CreateTag(String),
    /// 新建注释标签（名称 + 注释）。
    CreateTagAnnotated(String, String),
    DeleteTag(String),
    Fetch,
    Pull,
    Push,
    PublishBranch(String),
    /// 部分暂存：对索引正向 / 反向应用单个 hunk 的 patch。
    ApplyHunk {
        patch: String,
        reverse: bool,
    },
    CherryPick(String),
    Revert(String),
    CreateBranchAt(String, String),
    StashPush {
        message: Option<String>,
        include_untracked: bool,
    },
    StashApply(String),
    StashPop(String),
    StashDrop(String),
    AddToGitignore(Vec<String>),
    /// 继续进行中的 merge / rebase / cherry-pick / revert。
    MergeContinue(MergeState),
    /// 放弃进行中的多步操作。
    MergeAbort(MergeState),
    /// 删除未跟踪文件 / 目录（设计文档 §3.3 承诺）。
    DeleteUntracked(Vec<String>),
}

impl GitAction {
    fn path_count(&self) -> usize {
        match self {
            GitAction::Stage(paths) | GitAction::Unstage(paths) | GitAction::Discard(paths) => {
                paths.len()
            }
            GitAction::DeleteUntracked(paths) => paths.len(),
            GitAction::Commit(_)
            | GitAction::AmendCommit(_)
            | GitAction::SwitchBranch(_)
            | GitAction::CreateBranch(_)
            | GitAction::DeleteBranch(_)
            | GitAction::RenameBranch(_, _)
            | GitAction::CheckoutTag(_)
            | GitAction::CreateTag(_)
            | GitAction::CreateTagAnnotated(_, _)
            | GitAction::DeleteTag(_)
            | GitAction::Fetch
            | GitAction::Pull
            | GitAction::Push
            | GitAction::PublishBranch(_)
            | GitAction::ApplyHunk { .. }
            | GitAction::CherryPick(_)
            | GitAction::Revert(_)
            | GitAction::CreateBranchAt(_, _)
            | GitAction::StashPush { .. }
            | GitAction::StashApply(_)
            | GitAction::StashPop(_)
            | GitAction::StashDrop(_)
            | GitAction::AddToGitignore(_)
            | GitAction::MergeContinue(_)
            | GitAction::MergeAbort(_) => 0,
        }
    }

    fn ok_label(&self) -> String {
        match self {
            GitAction::Stage(_) => format!("已暂存 {} 个文件", self.path_count()),
            GitAction::Unstage(_) => format!("已取消暂存 {} 个文件", self.path_count()),
            GitAction::Discard(_) => format!("已丢弃 {} 个文件的改动", self.path_count()),
            GitAction::Commit(_) => "已提交".into(),
            GitAction::AmendCommit(_) => "已修补上次提交".into(),
            GitAction::SwitchBranch(name) => format!("已切换到 {name}"),
            GitAction::CreateBranch(name) => format!("已新建并切换到 {name}"),
            GitAction::DeleteBranch(name) => format!("已删除分支 {name}"),
            GitAction::RenameBranch(_, new) => format!("已重命名为 {new}"),
            GitAction::CheckoutTag(name) => format!("已检出标签 {name}"),
            GitAction::CreateTag(name) => format!("已新建标签 {name}"),
            GitAction::CreateTagAnnotated(name, _) => format!("已新建注释标签 {name}"),
            GitAction::DeleteTag(name) => format!("已删除标签 {name}"),
            GitAction::Fetch => "已获取远程更新".into(),
            GitAction::Pull => "已拉取远程更新".into(),
            GitAction::Push => "已推送".into(),
            GitAction::PublishBranch(name) => format!("已发布分支 {name} 到 origin"),
            GitAction::ApplyHunk { reverse: true, .. } => "已取消暂存所选代码块".into(),
            GitAction::ApplyHunk { .. } => "已暂存所选代码块".into(),
            GitAction::CherryPick(_) => "已摘取所选提交".into(),
            GitAction::Revert(_) => "已还原所选提交".into(),
            GitAction::CreateBranchAt(_, name) => format!("已从此提交建分支 {name}"),
            GitAction::StashPush { .. } => "已保存到 stash".into(),
            GitAction::StashApply(_) => "已应用 stash（保留记录）".into(),
            GitAction::StashPop(_) => "已恢复 stash".into(),
            GitAction::StashDrop(_) => "已删除 stash".into(),
            GitAction::AddToGitignore(paths) => {
                if paths.len() == 1 {
                    format!("已添加 {} 到 .gitignore", paths[0])
                } else {
                    format!("已添加 {} 条路径到 .gitignore", paths.len())
                }
            }
            GitAction::MergeContinue(_) => "已继续多步操作".into(),
            GitAction::MergeAbort(_) => "已放弃多步操作".into(),
            GitAction::DeleteUntracked(_) => {
                format!("已删除 {} 个未跟踪文件", self.path_count())
            }
        }
    }
}

/// 确认弹窗的用途（丢弃 / stash / 分支切换 / 分支删除共用一套模态）。
#[derive(Debug, Clone)]
pub(super) enum GitConfirmKind {
    Discard(Vec<String>),
    StashDrop(String),
    /// 切换分支且工作区有未暂存改动（设计方案 §1.2 承诺的二次确认）。
    BranchSwitch(String),
    BranchDelete(String),
    TagDelete(String),
    /// 摘取提交（破坏性：会改动当前分支历史，需二次确认）。
    CherryPick(String),
    /// 还原提交（破坏性：生成反向提交，需二次确认）。
    Revert(String),
    /// 删除未跟踪文件（破坏性：直接删盘，需二次确认）。
    DeleteUntracked(Vec<String>),
}

/// 写操作前的确认弹窗状态。
pub(super) struct GitConfirmState {
    pub kind: GitConfirmKind,
}

/// 文本输入提示弹窗的用途（重命名分支 / 新建标签）。
#[derive(Debug, Clone)]
pub(super) enum GitPromptKind {
    RenameBranch(String),
    CreateTag,
    /// 新建注释标签（单行输入作为标签名，注释取同名）。
    CreateTagAnnotated,
    CreateBranchAt(String),
}

/// 文本输入提示弹窗状态。
pub(super) struct GitPromptState {
    pub kind: GitPromptKind,
    pub input: gpui::Entity<TextInput>,
}

/// 更改列表行右键菜单：目标文件信息 + 屏幕坐标 + 行索引（用于批量选中集合）。
pub(super) struct GitRowMenuState {
    pub position: Point<Pixels>,
    pub display: String,
    pub abs: PathBuf,
    pub staged: bool,
    pub untracked: bool,
    pub index: usize,
}

/// 历史提交行的右键菜单：记录目标提交与屏幕坐标（按 id 定位，滚动后仍指向同一提交）。
pub(super) struct GitCommitMenuState {
    pub position: Point<Pixels>,
    /// 完整提交哈希。
    pub id: String,
    /// 提交主题（复制用）。
    pub subject: String,
}

/// 贮藏行的「⋯」菜单：预览 / 恢复 / 删除（应用作为常驻主操作留在行内）。
pub(super) struct GitStashMenuState {
    pub position: Point<Pixels>,
    pub selector: String,
}

/// 打开「重命名分支」提示弹窗，输入框预填当前分支名。
pub(super) fn open_rename_branch_prompt(
    root: &mut Root,
    old: String,
    window: &mut Window,
    cx: &mut gpui::Context<Root>,
) {
    let theme = root.theme;
    let initial = old.clone();
    let input = cx.new(move |cx| {
        let mut input = TextInput::new("新分支名", cx);
        input.set_theme(theme, cx);
        input.set_content(initial, cx);
        input
    });
    input.read(cx).focus(window);
    root.git_prompt = Some(GitPromptState {
        kind: GitPromptKind::RenameBranch(old),
        input,
    });
    cx.notify();
}

/// 打开「新建标签」提示弹窗。
pub(super) fn open_create_tag_prompt(
    root: &mut Root,
    window: &mut Window,
    cx: &mut gpui::Context<Root>,
) {
    let theme = root.theme;
    let input = cx.new(move |cx| {
        let mut input = TextInput::new("标签名", cx);
        input.set_theme(theme, cx);
        input
    });
    input.read(cx).focus(window);
    root.git_prompt = Some(GitPromptState {
        kind: GitPromptKind::CreateTag,
        input,
    });
    cx.notify();
}

/// 打开「新建注释标签」提示弹窗（名称即注释）。
pub(super) fn open_create_annotated_tag_prompt(
    root: &mut Root,
    window: &mut Window,
    cx: &mut gpui::Context<Root>,
) {
    let theme = root.theme;
    let input = cx.new(move |cx| {
        let mut input = TextInput::new("标签名（同时作为注释）", cx);
        input.set_theme(theme, cx);
        input
    });
    input.read(cx).focus(window);
    root.git_prompt = Some(GitPromptState {
        kind: GitPromptKind::CreateTagAnnotated,
        input,
    });
    cx.notify();
}

/// 打开「从此提交建分支」提示弹窗（预填建议分支名）。
pub(super) fn open_create_branch_at_prompt(
    root: &mut Root,
    hash: String,
    window: &mut Window,
    cx: &mut gpui::Context<Root>,
) {
    let theme = root.theme;
    let initial = format!("branch-{}", &hash[..hash.len().min(7)]);
    let input = cx.new(move |cx| {
        let mut input = TextInput::new("新分支名", cx);
        input.set_theme(theme, cx);
        input.set_content(initial, cx);
        input
    });
    input.read(cx).focus(window);
    root.git_prompt = Some(GitPromptState {
        kind: GitPromptKind::CreateBranchAt(hash),
        input,
    });
    cx.notify();
}

/// 执行写操作并在完成后刷新状态；`Discard` 由确认弹窗确认后调用。
pub(super) fn run_action(root: &mut Root, action: GitAction, cx: &mut gpui::Context<Root>) {
    // 纵深防御：动作进行中不再派发第二个写进程（按钮置灰之外的第二道闸）。
    if root.git_panel.busy {
        return;
    }
    let Some(repo_root) = root.git_panel.repo_root.clone() else {
        return;
    };
    let generation = {
        let panel = &mut root.git_panel;
        panel.generation = panel.generation.wrapping_add(1);
        panel.busy = true;
        panel.footer = None;
        panel.generation
    };
    let client = root.git_panel.client.clone();
    let writer = root.git_panel.writer.clone();
    let browser = root.git_panel.browser.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let ok_label = action.ok_label();
    let is_stash_action = matches!(
        action,
        GitAction::StashPush { .. }
            | GitAction::StashApply(_)
            | GitAction::StashPop(_)
            | GitAction::StashDrop(_)
    );
    let closes_branch_menu = matches!(
        action,
        GitAction::SwitchBranch(_)
            | GitAction::CreateBranch(_)
            | GitAction::DeleteBranch(_)
            | GitAction::RenameBranch(_, _)
    );
    // 标签增删：菜单保持打开，重新拉取分支 + 标签列表以即时反映。
    let refreshes_tags = matches!(
        action,
        GitAction::CreateTag(_) | GitAction::CreateTagAnnotated(_, _) | GitAction::DeleteTag(_)
    );
    // 会新增/改写提交的操作：成功后历史缓存必须失效（否则「最近提交」看不到刚提交的那一条）。
    let refreshes_log = matches!(
        action,
        GitAction::Commit(_)
            | GitAction::AmendCommit(_)
            | GitAction::CherryPick(_)
            | GitAction::Revert(_)
            | GitAction::MergeContinue(_)
    );
    // 部分暂存会改变索引 → 完成后需要重取当前 diff 视图并清除行选择。
    let is_apply_hunk = matches!(action, GitAction::ApplyHunk { .. });
    let action_for_thread = action.clone();
    std::thread::spawn(move || {
        let op = match &action_for_thread {
            GitAction::Stage(paths) => writer.stage(&repo_root, paths),
            GitAction::Unstage(paths) => writer.unstage(&repo_root, paths),
            GitAction::Discard(paths) => writer.discard(&repo_root, paths),
            GitAction::Commit(message) => writer.commit(&repo_root, message),
            GitAction::AmendCommit(message) => writer.amend_commit(&repo_root, message),
            GitAction::SwitchBranch(branch) => writer.switch_branch(&repo_root, branch),
            GitAction::CreateBranch(branch) => writer.create_branch(&repo_root, branch),
            GitAction::DeleteBranch(branch) => writer.delete_branch(&repo_root, branch),
            GitAction::RenameBranch(old, new) => writer.rename_branch(&repo_root, old, new),
            GitAction::CheckoutTag(name) => writer.checkout(&repo_root, name),
            GitAction::CreateTag(name) => writer.create_tag(&repo_root, name),
            GitAction::CreateTagAnnotated(name, message) => {
                writer.create_tag_annotated(&repo_root, name, message)
            }
            GitAction::DeleteTag(name) => writer.delete_tag(&repo_root, name),
            GitAction::Fetch => writer.fetch(&repo_root),
            GitAction::Pull => writer.pull(&repo_root),
            GitAction::Push => writer.push(&repo_root),
            GitAction::PublishBranch(branch) => writer.publish_branch(&repo_root, branch),
            GitAction::ApplyHunk { patch, reverse } => {
                writer.apply_patch_cached(&repo_root, patch, *reverse)
            }
            GitAction::CherryPick(hash) => writer.cherry_pick(&repo_root, hash),
            GitAction::Revert(hash) => writer.revert(&repo_root, hash),
            GitAction::CreateBranchAt(name, hash) => {
                writer.create_branch_at(&repo_root, name, hash)
            }
            GitAction::StashPush {
                message,
                include_untracked,
            } => writer.stash_push(&repo_root, message.as_deref(), *include_untracked),
            GitAction::StashApply(selector) => writer.stash_apply(&repo_root, selector),
            GitAction::StashPop(selector) => writer.stash_pop(&repo_root, selector),
            GitAction::StashDrop(selector) => writer.stash_drop(&repo_root, selector),
            GitAction::AddToGitignore(paths) => writer.add_to_gitignore(&repo_root, paths),
            GitAction::MergeContinue(state) => writer.merge_state_continue(&repo_root, *state),
            GitAction::MergeAbort(state) => writer.merge_state_abort(&repo_root, *state),
            GitAction::DeleteUntracked(paths) => writer.delete_untracked(&repo_root, paths),
        };
        let snapshot = client.refresh(&repo_root);
        let staged = browser.numstat(&repo_root, true).unwrap_or_default();
        let unstaged = browser.numstat(&repo_root, false).unwrap_or_default();
        match &op {
            Ok(()) => {
                tracing::info!(action = ?action_for_thread, "git 写操作成功")
            }
            Err(err) => {
                tracing::warn!(action = ?action_for_thread, error = %err, "git 写操作失败")
            }
        }
        let _ = tx.send((op, snapshot, staged, unstaged));
    });

    let task = cx.spawn(async move |this, cx| {
        loop {
            match rx.try_recv() {
                Ok((op, snapshot, staged, unstaged)) => {
                    let mut refetch_log = false;
                    let mut footer_ok = false;
                    let _ = this.update(cx, |root, cx| {
                        let panel = &mut root.git_panel;
                        if panel.accept(generation, snapshot) {
                            panel.apply_numstat(&staged, &unstaged);
                            panel.busy = false;
                            if is_stash_action {
                                panel.stashes_loaded = false;
                            }
                            if refreshes_tags {
                                panel.branches_loaded = false;
                            }
                            if is_apply_hunk {
                                panel.selected_lines = None;
                            }
                            if closes_branch_menu {
                                panel.branch_menu = false;
                                panel.branches_loaded = false;
                                // 分支变了：历史缓存必须失效，否则 History 继续显示旧分支的提交。
                                panel.log.clear();
                                panel.log_seq = panel.log_seq.wrapping_add(1);
                                panel.log_loading = false;
                            }
                            if refreshes_log {
                                // 提交 / 修补 / 拣选 / 还原后历史已变：清缓存并重拉。
                                panel.log.clear();
                                panel.log_seq = panel.log_seq.wrapping_add(1);
                                panel.log_loading = false;
                                // 旧选中索引可能指向别的提交，直接清空避免错位高亮。
                                panel.history_selected = None;
                            }
                            // 仅在正停留在历史视图时才需要立刻重拉；其它视图切回时靠 set_view 懒加载。
                            refetch_log = (closes_branch_menu || refreshes_log)
                                && panel.view == GitView::History;
                            // 提交失败（如 pre-commit hook 拒绝）时保留消息，供修正后重试。
                            let op_ok = op.is_ok();
                            panel.footer = Some(match op {
                                Ok(()) => {
                                    if matches!(
                                        action,
                                        GitAction::Commit(_) | GitAction::AmendCommit(_)
                                    ) && let Some(input) = panel.commit_input.as_ref()
                                    {
                                        input.update(cx, |editor, cx| editor.restore_text("", cx));
                                    }
                                    ok_label
                                }
                                Err(err) => err.to_string(),
                            });
                            panel.footer_kind = if op_ok {
                                FooterKind::Ok
                            } else {
                                FooterKind::Err
                            };
                            footer_ok = op_ok;
                            cx.notify();
                        }
                    });
                    if refetch_log {
                        let _ = this.update(cx, fetch_log);
                    }
                    if is_stash_action {
                        let _ = this.update(cx, fetch_stashes);
                    }
                    if refreshes_tags {
                        let _ = this.update(cx, fetch_branches);
                    }
                    if is_apply_hunk {
                        let _ = this.update(cx, reload_open_diff);
                    }
                    if footer_ok {
                        // 成功提示 4s 后自动消退（若代次已变则不动，避免清掉新消息）。
                        cx.background_executor().timer(Duration::from_secs(4)).await;
                        let _ = this.update(cx, |root, cx| {
                            if root.git_panel.generation == generation
                                && root.git_panel.footer_kind == FooterKind::Ok
                            {
                                root.git_panel.footer = None;
                                root.git_panel.footer_kind = FooterKind::Info;
                                cx.notify();
                            }
                        });
                    }
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
            }
        }
    });
    root.git_panel.task = Some(task);
    cx.notify();
}

/// 首次渲染提交框时创建紧凑多行编辑器。
pub(super) fn ensure_commit_input(root: &mut Root, cx: &mut gpui::Context<Root>) {
    if root.git_panel.commit_input.is_some() {
        return;
    }
    let theme = root.theme;
    let mut prefs = root.prefs.clone();
    // 提交框窄小，右侧 minimap 缩略图纯属干扰，单独关掉（不影响主编辑器）。
    prefs.show_minimap = false;
    let doc = TextDocument::new("");
    let meta = DocumentMeta {
        path: None,
        encoding: EncodingId::Utf8,
        eol: LineEnding::Lf,
        language: detect_language("COMMIT_EDITMSG", ""),
    };
    let editor = cx.new(move |cx| {
        let mut editor = CodeEditor::new(doc, meta, theme, cx);
        editor.set_compact(true, cx);
        editor.set_show_line_numbers(false, cx);
        editor.set_prefs(prefs, cx);
        editor
    });
    root.git_panel.commit_input = Some(editor);
    cx.notify();
}

/// 提交框当前文本。
pub(super) fn commit_message(root: &Root, cx: &mut gpui::Context<Root>) -> String {
    root.git_panel
        .commit_input
        .as_ref()
        .map(|e| e.read(cx).text())
        .unwrap_or_default()
}

/// `Ctrl+Enter` 提交：仅在面板可见、非忙碌、有暂存且消息非空且无冲突时执行。
pub(super) fn commit_from_input(root: &mut Root, cx: &mut gpui::Context<Root>) {
    if !is_visible(root) || root.git_panel.busy || root.git_panel.diff.is_some() {
        return;
    }
    let (staged, conflicts) = root
        .git_panel
        .status
        .as_ref()
        .map(|status| (status.staged_count(), status.has_conflicts()))
        .unwrap_or((0, false));
    let message = commit_message(root, cx);
    if staged == 0 || message.trim().is_empty() || conflicts {
        return;
    }
    run_action(root, GitAction::Commit(message), cx);
}

/// 是否有任何「仓库内已打开且未保存」的标签：Git 将使用磁盘内容而非缓冲。
pub(super) fn has_dirty_tabs_under_repo(root: &Root, cx: &mut gpui::Context<Root>) -> bool {
    let Some(repo_root) = root.git_panel.repo_root.as_ref() else {
        return false;
    };
    root.tabs.iter().any(|entry| {
        let editor = entry.item.editor.read(cx);
        editor.is_dirty()
            && editor
                .meta()
                .path
                .as_ref()
                .is_some_and(|p| p.starts_with(repo_root))
    })
}
/// 切换主视图；进入历史时惰性拉取提交列表。
pub(super) fn set_view(root: &mut Root, view: GitView, cx: &mut gpui::Context<Root>) {
    root.git_panel.view = view;
    root.git_panel.diff = None;
    root.git_commit_menu = None;
    root.git_stash_menu = None;
    if view == GitView::History && root.git_panel.log.is_empty() && !root.git_panel.log_loading {
        fetch_log(root, cx);
    }
    if view == GitView::Stash && !root.git_panel.stashes_loaded {
        fetch_stashes(root, cx);
    }
    cx.notify();
}

/// 后台拉取最近提交。
pub(super) fn fetch_log(root: &mut Root, cx: &mut gpui::Context<Root>) {
    let Some(repo) = root.git_panel.repo_root.clone() else {
        return;
    };
    let seq = {
        let panel = &mut root.git_panel;
        panel.log_seq = panel.log_seq.wrapping_add(1);
        panel.log_loading = true;
        panel.log_seq
    };
    let browser = root.git_panel.browser.clone();
    let limit = root.git_panel.log_limit;
    let history_path = root.git_panel.history_path.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = match history_path.as_deref() {
            Some(path) => browser.log_follow(&repo, path, limit),
            None => browser.log(&repo, limit),
        };
        let _ = tx.send(result);
    });
    let task = cx.spawn(async move |this, cx| {
        loop {
            match rx.try_recv() {
                Ok(result) => {
                    let _ = this.update(cx, |root, cx| {
                        let panel = &mut root.git_panel;
                        if panel.log_seq == seq {
                            panel.log_loading = false;
                            match result {
                                Ok(log) => panel.log = log,
                                Err(err) => panel.footer = Some(err.to_string()),
                            }
                            cx.notify();
                        }
                    });
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
            }
        }
    });
    root.git_panel.log_task = Some(task);
    cx.notify();
}

/// 打开某文件的工作区 / 暂存区差异。
/// 把工作区 diff 的逐行标记写给已打开的同名文件编辑器（gutter 色条）。
fn apply_diff_marks(root: &mut Root, files: &[DiffFile], cx: &mut gpui::Context<Root>) {
    let Some(repo) = root.git_panel.repo_root.clone() else {
        return;
    };
    for (rel, marks) in nn_git::changed_lines_map(files) {
        let abs = repo.join(&rel);
        let Some(index) = root.tabs.find_path(&abs) else {
            continue;
        };
        let editor = root.tabs.get(index).expect("刚校验过").item.editor.clone();
        let max = marks.iter().map(|(line, _)| *line).max().unwrap_or(0);
        if max == 0 {
            editor.update(cx, |editor, cx| editor.clear_line_diff(cx));
            continue;
        }
        let mut values = vec![0u8; max];
        for (line, tag) in marks {
            let idx = line.saturating_sub(1);
            if idx < values.len() {
                let kind = if tag == nn_git::DiffTag::Insert { 1 } else { 2 };
                if values[idx] == 0 || kind == 1 {
                    values[idx] = kind;
                }
            }
        }
        editor.update(cx, |editor, cx| editor.set_line_diff(values, cx));
    }
}

pub(super) fn open_diff(
    root: &mut Root,
    title: String,
    paths: Vec<String>,
    staged: bool,
    cx: &mut gpui::Context<Root>,
) {
    root.git_panel.selected_lines = None;
    let Some(repo) = root.git_panel.repo_root.clone() else {
        return;
    };
    let seq = {
        let panel = &mut root.git_panel;
        panel.diff_seq = panel.diff_seq.wrapping_add(1);
        panel.diff = Some(DiffViewState {
            kind: DiffKind::Worktree,
            title: title.clone(),
            paths: paths.clone(),
            staged,
            hash: None,
            files: Vec::new(),
            loading: true,
            error: None,
            scroll: ScrollHandle::new(),
        });
        panel.diff_kind = DiffKind::Worktree;
        panel.diff_title = title;
        panel.diff_paths = paths.clone();
        panel.diff_staged = staged;
        panel.diff_hash = None;
        panel.diff_seq
    };
    let ignore = root.git_panel.diff_ignore_whitespace;
    let browser = root.git_panel.browser.clone();
    let paths_for_thread = paths.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(browser.diff(&repo, &paths_for_thread, staged, ignore));
    });
    let task = cx.spawn(async move |this, cx| {
        loop {
            match rx.try_recv() {
                Ok(result) => {
                    let _ = this.update(cx, |root, cx| {
                        let mut marks: Option<Vec<DiffFile>> = None;
                        {
                            let panel = &mut root.git_panel;
                            if panel.diff_seq == seq
                                && let Some(view) = panel.diff.as_mut()
                            {
                                view.loading = false;
                                match result {
                                    Ok(files) => {
                                        marks = Some(files.clone());
                                        view.files = files;
                                    }
                                    Err(err) => view.error = Some(err.to_string()),
                                }
                                cx.notify();
                            }
                        }
                        if let Some(files) = marks {
                            apply_diff_marks(root, &files, cx);
                        }
                    });
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
            }
        }
    });
    root.git_panel.diff_task = Some(task);
    cx.notify();
}

/// 重取当前打开的工作区 / 暂存区 diff（部分暂存后立即反映，避免按钮基于过期 hunk）。
fn reload_open_diff(root: &mut Root, cx: &mut gpui::Context<Root>) {
    let Some((title, paths, staged)) = root.git_panel.diff.as_ref().and_then(|diff| {
        matches!(diff.kind, DiffKind::Worktree)
            .then(|| (diff.title.clone(), diff.paths.clone(), diff.staged))
    }) else {
        return;
    };
    open_diff(root, title, paths, staged, cx);
}

/// 打开某个提交的差异。
pub(super) fn open_commit_diff(
    root: &mut Root,
    hash: String,
    short_id: String,
    cx: &mut gpui::Context<Root>,
) {
    root.git_panel.selected_lines = None;
    let Some(repo) = root.git_panel.repo_root.clone() else {
        return;
    };
    let seq = {
        let panel = &mut root.git_panel;
        panel.diff_seq = panel.diff_seq.wrapping_add(1);
        let title = format!("提交 {short_id}");
        panel.diff = Some(DiffViewState {
            kind: DiffKind::Commit,
            title: title.clone(),
            paths: Vec::new(),
            staged: false,
            hash: Some(hash.clone()),
            files: Vec::new(),
            loading: true,
            error: None,
            scroll: ScrollHandle::new(),
        });
        panel.diff_kind = DiffKind::Commit;
        panel.diff_title = title.clone();
        panel.diff_hash = Some(hash.clone());
        panel.diff_seq
    };
    let browser = root.git_panel.browser.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(browser.show(&repo, &hash));
    });
    let task = cx.spawn(async move |this, cx| {
        loop {
            match rx.try_recv() {
                Ok(result) => {
                    let _ = this.update(cx, |root, cx| {
                        let panel = &mut root.git_panel;
                        if panel.diff_seq == seq
                            && let Some(view) = panel.diff.as_mut()
                        {
                            view.loading = false;
                            match result {
                                Ok(files) => view.files = files,
                                Err(err) => view.error = Some(err.to_string()),
                            }
                            cx.notify();
                        }
                    });
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
            }
        }
    });
    root.git_panel.diff_task = Some(task);
    cx.notify();
}

/// 后台拉取 stash 列表。
pub(super) fn fetch_stashes(root: &mut Root, cx: &mut gpui::Context<Root>) {
    let Some(repo) = root.git_panel.repo_root.clone() else {
        return;
    };
    let seq = {
        let panel = &mut root.git_panel;
        panel.stashes_seq = panel.stashes_seq.wrapping_add(1);
        panel.stashes_seq
    };
    let browser = root.git_panel.browser.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(browser.stashes(&repo));
    });
    let task = cx.spawn(async move |this, cx| {
        loop {
            match rx.try_recv() {
                Ok(result) => {
                    let _ = this.update(cx, |root, cx| {
                        let panel = &mut root.git_panel;
                        if panel.stashes_seq == seq {
                            panel.stashes_loaded = true;
                            match result {
                                Ok(stashes) => panel.stashes = stashes,
                                Err(err) => panel.footer = Some(err.to_string()),
                            }
                            cx.notify();
                        }
                    });
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
            }
        }
    });
    root.git_panel.stashes_task = Some(task);
    cx.notify();
}

/// 在编辑区打开 stash 的只读 diff 标签（`git stash show -p`）。
pub(super) fn open_stash_preview(root: &mut Root, selector: String, cx: &mut gpui::Context<Root>) {
    let Some(repo) = root.git_panel.repo_root.clone() else {
        return;
    };
    let browser = root.git_panel.browser.clone();
    let title = format!("Stash · {selector}");
    let selector_for_thread = selector.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(browser.stash_show_text(&repo, &selector_for_thread));
    });
    let task = cx.spawn(async move |this, cx| {
        loop {
            match rx.try_recv() {
                Ok(result) => {
                    let _ = this.update(cx, |root, cx| match result {
                        Ok(text) if text.is_empty() => {
                            root.git_panel.footer = Some("stash 没有可显示的差异".into());
                            cx.notify();
                        }
                        Ok(text) => {
                            let _ = root.open_diff_tab(title.clone(), text, cx);
                        }
                        Err(err) => {
                            root.git_panel.footer = Some(err.to_string());
                            cx.notify();
                        }
                    });
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
            }
        }
    });
    root.git_panel.diff_task = Some(task);
    cx.notify();
}

/// 拉取更多历史（每次 +50，上限 500）。
pub(super) fn load_more_history(root: &mut Root, cx: &mut gpui::Context<Root>) {
    if root.git_panel.log_limit < 500 {
        root.git_panel.log_limit = (root.git_panel.log_limit + 50).min(500);
        fetch_log(root, cx);
    }
}

/// 打开提交详情：拉取完整 diff，面板列文件，并在编辑区打开只读 diff 标签。
pub(super) fn open_commit_detail(root: &mut Root, entry: LogEntry, cx: &mut gpui::Context<Root>) {
    let Some(repo) = root.git_panel.repo_root.clone() else {
        return;
    };
    root.git_commit_menu = None;
    let hash = entry.id.clone();
    let short = entry.short_id.clone();
    root.git_panel.commit_detail = Some(CommitDetailState {
        entry,
        files: Vec::new(),
        loading: true,
        error: None,
        scroll: ScrollHandle::new(),
    });
    let browser = root.git_panel.browser.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(browser.show_text(&repo, &hash));
    });
    let task = cx.spawn(async move |this, cx| {
        loop {
            match rx.try_recv() {
                Ok(result) => {
                    let _ = this.update(cx, |root, cx| {
                        let Some(detail) = root.git_panel.commit_detail.as_mut() else {
                            return;
                        };
                        detail.loading = false;
                        match result {
                            Ok(text) => {
                                detail.files = parse_unified_diff(&text);
                                let title = format!("Diff · {short}");
                                root.open_diff_tab(title, text, cx);
                            }
                            Err(err) => detail.error = Some(err.to_string()),
                        }
                        cx.notify();
                    });
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
            }
        }
    });
    root.git_panel.diff_task = Some(task);
    cx.notify();
}

/// 打开提交内单个文件的 diff 标签。
pub(super) fn open_commit_file_diff(
    root: &mut Root,
    hash: String,
    short: String,
    path: String,
    cx: &mut gpui::Context<Root>,
) {
    let Some(repo) = root.git_panel.repo_root.clone() else {
        return;
    };
    let request_hash = hash.clone();
    let browser = root.git_panel.browser.clone();
    let path_for_show = path.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(browser.show_file_text(&repo, &request_hash, &path_for_show));
    });
    let task = cx.spawn(async move |this, cx| {
        loop {
            match rx.try_recv() {
                Ok(result) => {
                    let _ = this.update(cx, |root, cx| match result {
                        Ok(text) => {
                            let title = format!("Diff · {short} · {path}");
                            let panel = &mut root.git_panel;
                            panel.diff = Some(DiffViewState {
                                kind: DiffKind::CommitFile,
                                title: title.clone(),
                                paths: vec![path.clone()],
                                staged: false,
                                hash: Some(hash.clone()),
                                files: Vec::new(),
                                loading: false,
                                error: None,
                                scroll: ScrollHandle::new(),
                            });
                            panel.diff_kind = DiffKind::CommitFile;
                            panel.diff_title = title.clone();
                            panel.diff_paths = vec![path];
                            panel.diff_hash = Some(hash);
                            root.open_diff_tab(title, text, cx);
                        }
                        Err(err) => {
                            root.git_panel.footer = Some(err.to_string());
                            cx.notify();
                        }
                    });
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
            }
        }
    });
    root.git_panel.diff_task = Some(task);
    cx.notify();
}

/// 工作区 / 暂存区文件的 diff 打开到编辑区（只读标签）。
pub(super) fn open_worktree_diff_editor(
    root: &mut Root,
    title: String,
    paths: Vec<String>,
    staged: bool,
    ignore_whitespace: bool,
    cx: &mut gpui::Context<Root>,
) {
    let Some(repo) = root.git_panel.repo_root.clone() else {
        return;
    };
    let browser = root.git_panel.browser.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(browser.diff_text(&repo, &paths, staged, ignore_whitespace));
    });
    let task = cx.spawn(async move |this, cx| {
        loop {
            match rx.try_recv() {
                Ok(result) => {
                    let _ = this.update(cx, |root, cx| match result {
                        Ok(text) if text.is_empty() => {
                            root.git_panel.footer = Some("没有可显示的差异".into());
                            cx.notify();
                        }
                        Ok(text) => {
                            let label = format!("Diff · {title}");
                            root.open_diff_tab(label, text, cx);
                        }
                        Err(err) => {
                            root.git_panel.footer = Some(err.to_string());
                            cx.notify();
                        }
                    });
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
            }
        }
    });
    root.git_panel.diff_task = Some(task);
    cx.notify();
}

/// 收起差异视图，回到当前主视图。
pub(super) fn close_diff(root: &mut Root, cx: &mut gpui::Context<Root>) {
    root.git_panel.diff = None;
    cx.notify();
}

/// 打开 / 收起分支菜单，首次打开时拉取分支列表。
pub(super) fn toggle_branch_menu(
    root: &mut Root,
    window: &mut Window,
    cx: &mut gpui::Context<Root>,
) {
    root.git_panel.branch_menu = !root.git_panel.branch_menu;
    let opened = root.git_panel.branch_menu;
    if opened && !root.git_panel.branches_loaded {
        fetch_branches(root, cx);
    }
    ensure_branch_input(root, cx);
    // 打开后把键盘焦点交给新分支输入框，避免键入落进背后的编辑器。
    if opened {
        if let Some(input) = root.git_panel.branch_input.as_ref() {
            input.read(cx).focus(window);
        }
    } else {
        // 关闭菜单后把焦点还给编辑器，避免焦点留在已不渲染的输入框上。
        root.focus_active(window, cx);
    }
    cx.notify();
}

/// 后台拉取本地分支。
pub(super) fn fetch_branches(root: &mut Root, cx: &mut gpui::Context<Root>) {
    let Some(repo) = root.git_panel.repo_root.clone() else {
        return;
    };
    let seq = {
        let panel = &mut root.git_panel;
        panel.branches_seq = panel.branches_seq.wrapping_add(1);
        panel.branches_seq
    };
    let browser = root.git_panel.browser.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let branches = browser.branches(&repo);
        let tags = browser.tags(&repo);
        let _ = tx.send(match (branches, tags) {
            (Ok(branches), Ok(tags)) => Ok((branches, tags)),
            (Err(err), _) | (_, Err(err)) => Err(err),
        });
    });
    let task = cx.spawn(async move |this, cx| {
        loop {
            match rx.try_recv() {
                Ok(result) => {
                    let _ = this.update(cx, |root, cx| {
                        let panel = &mut root.git_panel;
                        if panel.branches_seq == seq {
                            panel.branches_loaded = true;
                            match result {
                                Ok((branches, tags)) => {
                                    panel.branches = branches;
                                    panel.tags = tags;
                                }
                                Err(err) => panel.footer = Some(err.to_string()),
                            }
                            cx.notify();
                        }
                    });
                    return;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
            }
        }
    });
    root.git_panel.branches_task = Some(task);
    cx.notify();
}

fn ensure_branch_input(root: &mut Root, cx: &mut gpui::Context<Root>) {
    if root.git_panel.branch_input.is_some() {
        return;
    }
    let theme = root.theme;
    let input = cx.new(|cx| {
        let mut input = TextInput::new("新分支名", cx);
        input.set_theme(theme, cx);
        input
    });
    root.git_panel.branch_input = Some(input);
}

pub(super) fn branch_input_text(root: &Root, cx: &mut gpui::Context<Root>) -> String {
    root.git_panel
        .branch_input
        .as_ref()
        .map(|input| input.read(cx).content())
        .unwrap_or_default()
}

/// 更改视图当前可见的行（有过滤时只保留匹配的文件行）。
pub(super) fn current_rows(root: &Root, cx: &mut gpui::Context<Root>) -> Vec<GitRow> {
    let (Some(status), Some(repo_root)) = (
        root.git_panel.status.as_ref(),
        root.git_panel.repo_root.as_ref(),
    ) else {
        return Vec::new();
    };
    let rows = build_rows(status, repo_root);
    let query = root
        .git_panel
        .changes_filter
        .as_ref()
        .map(|input| input.read(cx).content().to_lowercase())
        .unwrap_or_default();
    if query.is_empty() {
        rows
    } else {
        rows.into_iter()
            .filter(|row| match row {
                GitRow::File { display, .. } => display.to_lowercase().contains(&query),
                GitRow::Group(_) => false,
            })
            .collect()
    }
}

fn ensure_changes_filter(root: &mut Root, cx: &mut gpui::Context<Root>) {
    if root.git_panel.changes_filter.is_some() {
        return;
    }
    let theme = root.theme;
    let input = cx.new(|cx| {
        let mut input = TextInput::new("过滤文件…", cx);
        input.set_theme(theme, cx);
        input
    });
    let sub = cx.subscribe(
        &input,
        |root: &mut Root, _, _: &nn_ui::text_input::TextInputChanged, cx| {
            root.git_panel.selected.clear();
            root.git_panel.selection_anchor = None;
            cx.notify();
        },
    );
    root.git_panel.changes_filter = Some(input);
    root.git_panel.filter_subs.push(sub);
}

/// 鼠标点击行选中：`ctrl` 点选切换，`shift` 范围延伸，否则单选。
fn select_row(
    root: &mut Root,
    index: usize,
    shift: bool,
    ctrl: bool,
    cx: &mut gpui::Context<Root>,
) {
    let panel = &mut root.git_panel;
    if ctrl {
        if panel.selected.contains(&index) {
            panel.selected.remove(&index);
        } else {
            panel.selected.insert(index);
        }
        panel.selection_anchor = Some(index);
    } else if shift {
        let anchor = panel
            .selection_anchor
            .or_else(|| panel.selected.iter().min().copied())
            .unwrap_or(index);
        let lo = anchor.min(index);
        let hi = anchor.max(index);
        panel.selected.clear();
        for i in lo..=hi {
            panel.selected.insert(i);
        }
    } else {
        panel.selected.clear();
        panel.selected.insert(index);
        panel.selection_anchor = Some(index);
    }
    cx.notify();
}

/// 更改列表键盘导航：在文件行之间前后移动（跳过分组标题）。
/// `shift`：从当前已选范围向目标延伸（范围选择）；`ctrl`：点选切换。
pub(super) fn navigate_changes(
    root: &mut Root,
    delta: i32,
    shift: bool,
    ctrl: bool,
    cx: &mut gpui::Context<Root>,
) {
    let rows = current_rows(root, cx);
    let files: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| matches!(row, GitRow::File { .. }))
        .map(|(index, _)| index)
        .collect();
    if files.is_empty() {
        return;
    }
    let cursor = root
        .git_panel
        .selection_anchor
        .or_else(|| root.git_panel.selected.iter().min().copied());
    let target = match cursor {
        Some(current) => {
            let pos = files.iter().position(|&i| i == current).unwrap_or(0) as i32;
            let len = files.len() as i32;
            let wrapped = (pos + delta).rem_euclid(len);
            files[wrapped as usize]
        }
        None if delta < 0 => files[files.len() - 1],
        None => files[0],
    };
    let panel = &mut root.git_panel;
    if ctrl {
        if panel.selected.contains(&target) {
            panel.selected.remove(&target);
        } else {
            panel.selected.insert(target);
        }
        panel.selection_anchor = Some(target);
    } else if shift {
        let anchor = panel
            .selection_anchor
            .or_else(|| panel.selected.iter().min().copied())
            .unwrap_or(target);
        let lo = anchor.min(target);
        let hi = anchor.max(target);
        panel.selected.clear();
        for i in lo..=hi {
            panel.selected.insert(i);
        }
    } else {
        panel.selected.clear();
        panel.selected.insert(target);
        panel.selection_anchor = Some(target);
    }
    cx.notify();
}

/// 当前被选中的文件行（用于单选 / 批量操作）。
fn selected_files(root: &Root, cx: &mut gpui::Context<Root>) -> Vec<(usize, GitRow)> {
    let rows = current_rows(root, cx);
    rows.into_iter()
        .enumerate()
        .filter(|(_, row)| matches!(row, GitRow::File { .. }))
        .filter(|(index, _)| root.git_panel.selected.contains(index))
        .collect()
}

/// 单选时返回第一个选中文件（键盘 Enter / Space / Delete 用）。
fn selected_file(root: &Root, cx: &mut gpui::Context<Root>) -> Option<(usize, GitRow)> {
    selected_files(root, cx).into_iter().next()
}

/// 键盘 / 点击：打开选中文件的 diff（未跟踪直接打开文件）。
pub(super) fn open_selected_change(root: &mut Root, cx: &mut gpui::Context<Root>) {
    let Some((
        _,
        GitRow::File {
            abs,
            display,
            staged,
            untracked,
            ..
        },
    )) = selected_file(root, cx)
    else {
        return;
    };
    if untracked {
        let _ = root.open_path(abs, cx);
    } else {
        open_worktree_diff_editor(root, display.clone(), vec![display], staged, false, cx);
    }
}

/// Space：暂存 / 取消暂存选中文件（多选时批量：优先暂存未暂存项，否则取消暂存）。
pub(super) fn toggle_selected_stage(root: &mut Root, cx: &mut gpui::Context<Root>) {
    let files = selected_files(root, cx);
    if files.is_empty() {
        return;
    }
    let mut unstaged = Vec::new();
    let mut staged = Vec::new();
    for (_, row) in files {
        if let GitRow::File {
            display,
            staged: is_staged,
            ..
        } = row
        {
            if is_staged {
                staged.push(display);
            } else {
                unstaged.push(display);
            }
        }
    }
    let action = if !unstaged.is_empty() {
        GitAction::Stage(unstaged)
    } else {
        GitAction::Unstage(staged)
    };
    run_action(root, action, cx);
}

/// Delete：丢弃选中文件的未暂存改动（多选批量；弹确认；未跟踪 / 已暂存跳过）。
pub(super) fn discard_selected_change(root: &mut Root, cx: &mut gpui::Context<Root>) {
    let mut paths = Vec::new();
    for (_, row) in selected_files(root, cx) {
        if let GitRow::File {
            display,
            staged,
            untracked,
            ..
        } = row
            && !staged
            && !untracked
        {
            paths.push(display);
        }
    }
    if paths.is_empty() {
        return;
    }
    root.git_confirm = Some(GitConfirmState {
        kind: GitConfirmKind::Discard(paths),
    });
    cx.notify();
}

pub(super) fn build_rows(status: &RepoStatus, repo_root: &Path) -> Vec<GitRow> {
    let mut rows = Vec::new();

    let conflicts: Vec<&FileEntry> = status
        .entries
        .iter()
        .filter(|e| {
            e.index == Some(nn_git::StatusKind::Unmerged)
                || e.worktree == Some(nn_git::StatusKind::Unmerged)
        })
        .collect();
    if !conflicts.is_empty() {
        rows.push(GitRow::Group(format!("冲突 ({})", conflicts.len())));
        for entry in conflicts {
            rows.push(file_row(
                entry,
                repo_root,
                false,
                Some(nn_git::StatusKind::Unmerged),
            ));
        }
    }

    let staged: Vec<&FileEntry> = status
        .entries
        .iter()
        .filter(|e| e.is_staged() && e.index != Some(nn_git::StatusKind::Unmerged))
        .collect();
    if !staged.is_empty() {
        rows.push(GitRow::Group(format!("已暂存 ({})", staged.len())));
        for entry in staged {
            rows.push(file_row(entry, repo_root, true, entry.index));
        }
    }

    let changed: Vec<&FileEntry> = status
        .entries
        .iter()
        .filter(|e| {
            e.has_unstaged_changes()
                && !e.is_untracked()
                && e.worktree != Some(nn_git::StatusKind::Unmerged)
        })
        .collect();
    if !changed.is_empty() {
        rows.push(GitRow::Group(format!("更改 ({})", changed.len())));
        for entry in changed {
            rows.push(file_row(entry, repo_root, false, entry.worktree));
        }
    }

    let untracked: Vec<&FileEntry> = status.entries.iter().filter(|e| e.is_untracked()).collect();
    if !untracked.is_empty() {
        rows.push(GitRow::Group(format!("未跟踪 ({})", untracked.len())));
        for entry in untracked {
            rows.push(file_row(entry, repo_root, false, None));
        }
    }

    rows
}

fn file_row(
    entry: &FileEntry,
    repo_root: &Path,
    staged: bool,
    kind: Option<nn_git::StatusKind>,
) -> GitRow {
    let relative = entry
        .path
        .strip_prefix(repo_root)
        .unwrap_or(entry.path.as_path());
    GitRow::File {
        abs: repo_root.join(&entry.path),
        display: relative.display().to_string(),
        orig: entry.orig_path.as_ref().map(|p| p.display().to_string()),
        letter: kind
            .map(|k| k.letter())
            .unwrap_or(if entry.is_untracked() { '?' } else { '.' }),
        staged,
        untracked: entry.is_untracked(),
    }
}

/// 次要文字色：深色主题下把 muted 向 fg 提亮约 45%，避免 10-11px 小字在暗底上发灰、
/// 对比不足；浅色主题保持原 muted，不破坏浅色下的层级。
fn secondary_text(theme: nn_ui::Theme) -> u32 {
    if !theme.is_dark() {
        return theme.muted;
    }
    let mix = |shift: u32| {
        let m = ((theme.muted >> shift) & 0xff) as f32;
        let f = ((theme.fg >> shift) & 0xff) as f32;
        ((m * 0.55 + f * 0.45).round() as u32) & 0xff
    };
    (mix(16) << 16) | (mix(8) << 8) | mix(0)
}

fn status_color(letter: char, theme: nn_ui::Theme) -> u32 {
    match letter {
        'A' => theme.green,
        'D' | 'U' => theme.red,
        'M' | 'T' | 'R' | 'C' => theme.blue,
        '?' | '!' => secondary_text(theme),
        _ => theme.fg,
    }
}

/// Git 分支名字符合性校验（不允许 `..`、空格、`~ ^ : * ? [ \` 等）。
fn is_valid_branch_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.contains("..") {
        return false;
    }
    // 以 `-` / `.` 开头会干扰 git 选项解析，不可用。
    if trimmed.starts_with('-') || trimmed.starts_with('.') {
        return false;
    }
    !trimmed
        .chars()
        .any(|c| matches!(c, ' ' | '~' | '^' | ':' | '*' | '?' | '[' | '\\'))
}

fn branch_label(branch: &BranchStatus) -> String {
    let mut label = branch.label();
    if branch.ahead > 0 || branch.behind > 0 {
        label.push_str(&format!(" ↑{} ↓{}", branch.ahead, branch.behind));
    }
    label
}

/// 切换 diff 行是否自动换行（窄栏下比横向滚动更好用）。
pub(super) fn toggle_diff_wrap(root: &mut Root, cx: &mut gpui::Context<Root>) {
    root.git_panel.diff_wrap = !root.git_panel.diff_wrap;
    cx.notify();
}

/// 切换「忽略空白」并重取当前 diff。
pub(super) fn toggle_diff_whitespace(root: &mut Root, cx: &mut gpui::Context<Root>) {
    let Some(diff) = root.git_panel.diff.as_ref() else {
        return;
    };
    root.git_panel.diff_ignore_whitespace = !root.git_panel.diff_ignore_whitespace;
    let staged = diff.staged;
    let paths = diff.paths.clone();
    let hash = diff.hash.clone();
    match diff.kind {
        DiffKind::Worktree => {
            open_diff(root, diff.title.clone(), paths, staged, cx);
        }
        DiffKind::Commit => {
            let hash = hash.expect("commit hash");
            open_commit_diff(root, hash, diff.title.clone(), cx);
        }
        DiffKind::CommitFile => {
            let hash = hash.expect("commit hash");
            open_commit_file_diff(root, hash, diff.title.clone(), paths[0].clone(), cx);
        }
    }
}

pub(super) fn render(root: &mut Root, cx: &mut gpui::Context<Root>) -> AnyElement {
    let theme = root.theme;

    let header = render_header(root, cx);
    let branch_menu = root
        .git_panel
        .branch_menu
        .then(|| render_branch_menu(root, cx));
    let body = if root.git_panel.diff.is_some() {
        render_diff(root, cx)
    } else {
        match root.git_panel.view {
            GitView::Changes => render_changes(root, cx),
            GitView::History => render_history(root, cx),
            GitView::Stash => render_stash(root, cx),
        }
    };
    let footer = render_footer(root);

    gpui::div()
        .id("git-panel")
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .bg(rgb(theme.surface))
        // 默认前景色兜底：任何漏设 text_color 的文本都会继承主题 fg，
        // 而不是落到 gpui 的默认黑色（深色主题下会看不见）。
        .text_color(rgb(theme.fg))
        .track_focus(&root.git_panel_focus)
        .key_context("GitPanel")
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|root, _: &MouseDownEvent, window, _| {
                window.focus(&root.git_panel_focus);
            }),
        )
        .child(header)
        .children(branch_menu)
        .child(body)
        .child(footer)
        .into_any_element()
}

/// 顶部栏：返回 / 标题 / 分支 chip / 视图切换 / 刷新 / 收起。
fn render_header(root: &mut Root, cx: &mut gpui::Context<Root>) -> gpui::Div {
    let theme = root.theme;
    let diff_open = root.git_panel.diff.is_some();
    let view = root.git_panel.view;
    let branch = root
        .git_panel
        .status
        .as_ref()
        .map(|status| branch_label(&status.branch))
        .unwrap_or_else(|| "未检测到仓库".to_string());

    let mut left = gpui::div()
        .flex()
        .flex_1()
        .items_center()
        .gap_2()
        .min_w(px(0.))
        .overflow_hidden();
    if diff_open {
        left = left.child(icon_button(theme, "git-back", "‹", cx, |root, _, cx| {
            close_diff(root, cx);
        }));
    } else {
        left = left.child(
            gpui::div()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme.fg))
                .child("Git"),
        );
    }
    left = left.child(
        gpui::div()
            .id("git-branch-chip")
            .px_1()
            .min_w(px(0.))
            .rounded(px(4.))
            .bg(rgb(theme.body_bg))
            .text_size(px(11.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(theme.fg))
            .whitespace_nowrap()
            .overflow_hidden()
            .text_ellipsis()
            .cursor(CursorStyle::PointingHand)
            .hover(|style| style.bg(rgb(theme.control_bg)))
            .child(format!("{branch} ▾"))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _: &MouseDownEvent, window, cx| {
                    toggle_branch_menu(root, window, cx);
                }),
            ),
    );

    // 进行中的 merge / rebase / cherry-pick / revert 状态提示（MergeState 已解析）。
    if let Some(state) = root
        .git_panel
        .status
        .as_ref()
        .map(|status| status.merge_state)
        .filter(|state| state.is_active())
    {
        left = left
            .child(
                gpui::div()
                    .px_1()
                    .rounded(px(3.))
                    .bg(rgb(theme.body_bg))
                    .text_size(px(10.))
                    .text_color(rgb(theme.red))
                    .whitespace_nowrap()
                    .child(state.label()),
            )
            .child(
                gpui::div()
                    .id("git-merge-continue")
                    .px_1()
                    .rounded(px(3.))
                    .bg(rgb(theme.body_bg))
                    .text_size(px(10.))
                    .text_color(rgb(theme.blue))
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            run_action(root, GitAction::MergeContinue(state), cx);
                        }),
                    )
                    .child("继续"),
            )
            .child(
                gpui::div()
                    .id("git-merge-abort")
                    .px_1()
                    .rounded(px(3.))
                    .bg(rgb(theme.body_bg))
                    .text_size(px(10.))
                    .text_color(rgb(theme.muted))
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            run_action(root, GitAction::MergeAbort(state), cx);
                        }),
                    )
                    .child("放弃"),
            );
    }

    let mut right = gpui::div().flex().items_center().gap_1();
    if !diff_open {
        for (id, label, target, active) in [
            (
                "git-tab-changes",
                "更改",
                GitView::Changes,
                view == GitView::Changes,
            ),
            (
                "git-tab-history",
                "历史",
                GitView::History,
                view == GitView::History,
            ),
            (
                "git-tab-stash",
                "暂存",
                GitView::Stash,
                view == GitView::Stash,
            ),
        ] {
            right = right.child(
                gpui::div()
                    .id(id)
                    .relative()
                    .h(px(24.))
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded(px(4.))
                    .text_size(px(11.))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(rgb(if active {
                        theme.fg
                    } else {
                        secondary_text(theme)
                    }))
                    .cursor(CursorStyle::PointingHand)
                    .hover(move |style| style.bg(rgb(theme.body_bg)).text_color(rgb(theme.fg)))
                    .child(label)
                    .when(active, |d| {
                        d.child(
                            gpui::div()
                                .absolute()
                                .left(px(6.))
                                .right(px(6.))
                                .bottom(px(-5.))
                                .h(px(2.))
                                .rounded(px(1.))
                                .bg(rgb(theme.blue)),
                        )
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                            set_view(root, target, cx);
                        }),
                    ),
            );
        }
    }
    right = right
        .child(icon_button(
            theme,
            "git-refresh",
            "⟳",
            cx,
            |root, _, cx| {
                refresh(root, cx);
            },
        ))
        .child(icon_button(
            theme,
            "git-collapse",
            "×",
            cx,
            |root, _, cx| {
                root.sidebar_open = false;
                root.git_commit_menu = None;
                root.git_stash_menu = None;
                root.git_panel.task = None;
                root.git_panel.diff_task = None;
                root.git_panel.log_task = None;
                root.git_panel.branches_task = None;
                root.git_panel.busy = false;
                root.git_panel.generation = root.git_panel.generation.wrapping_add(1);
                cx.notify();
            },
        ));

    gpui::div()
        .flex()
        .items_center()
        .justify_between()
        .min_w(px(0.))
        .overflow_hidden()
        .h(px(34.))
        .px_2()
        .bg(rgb(theme.surface))
        .border_b_1()
        .border_color(rgb(theme.overlay))
        .child(left)
        .child(right)
}

/// 小图标 / 文本按钮。
fn icon_button(
    theme: nn_ui::Theme,
    id: &'static str,
    label: &'static str,
    cx: &mut gpui::Context<Root>,
    on_click: impl Fn(&mut Root, &MouseDownEvent, &mut gpui::Context<Root>) + 'static,
) -> gpui::Stateful<gpui::Div> {
    gpui::div()
        .id(id)
        .w(px(22.))
        .h(px(22.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .cursor(CursorStyle::PointingHand)
        .text_color(rgb(secondary_text(theme)))
        .hover(|style| style.bg(rgb(theme.body_bg)).text_color(rgb(theme.fg)))
        .child(label)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |root, event, _window, cx| {
                cx.stop_propagation();
                on_click(root, event, cx);
            }),
        )
}

/// 分支菜单：本地分支列表 + 新建分支。
/// 分支菜单里的远程操作行：左侧说明 + 右侧按钮。
fn remote_row(
    theme: nn_ui::Theme,
    id: &'static str,
    label: &'static str,
    btn_label: &'static str,
    action: GitAction,
    cx: &mut gpui::Context<Root>,
) -> gpui::Div {
    gpui::div()
        .px_1()
        .py_1()
        .flex()
        .items_center()
        .justify_between()
        .text_size(px(10.))
        .text_color(rgb(theme.blue))
        .child(label)
        .child(
            gpui::div()
                .id(id)
                .px_2()
                .py_1()
                .rounded(px(3.))
                .bg(rgb(theme.body_bg))
                .text_size(px(11.))
                .text_color(rgb(theme.blue))
                .cursor(CursorStyle::PointingHand)
                .child(btn_label)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                        run_action(root, action.clone(), cx);
                    }),
                ),
        )
}

fn render_branch_menu(root: &mut Root, cx: &mut gpui::Context<Root>) -> gpui::AnyElement {
    let theme = root.theme;
    ensure_branch_input(root, cx);
    let input = root.git_panel.branch_input.clone();
    let text = branch_input_text(root, cx);
    let can_create = !text.trim().is_empty() && is_valid_branch_name(&text);
    let branches = root.git_panel.branches.clone();
    let loaded = root.git_panel.branches_loaded;
    // 脏工作区切换确认（设计方案 §1.2 承诺）与当前分支名（删除按钮禁用）。
    let dirty = root
        .git_panel
        .status
        .as_ref()
        .is_some_and(|status| status.unstaged_count() > 0);
    let current_branch = root
        .git_panel
        .status
        .as_ref()
        .and_then(|status| status.branch.head.clone());

    let mut menu = gpui::div()
        .id("git-branch-menu")
        .flex()
        .flex_col()
        .gap_1()
        .px_2()
        .py_1()
        .bg(rgb(theme.body_bg))
        .border_b_1()
        .border_color(rgb(theme.overlay))
        .max_h(px(220.))
        .overflow_y_scroll();

    if !loaded {
        menu = menu.child(
            gpui::div()
                .text_size(px(11.))
                .text_color(rgb(secondary_text(theme)))
                .child("读取分支…"),
        );
    } else if branches.is_empty() {
        menu = menu.child(
            gpui::div()
                .text_size(px(11.))
                .text_color(rgb(secondary_text(theme)))
                .child("没有本地分支"),
        );
    } else {
        for branch in branches {
            let name = branch.name.clone();
            let delete_name = name.clone();
            let current_branch = current_branch.clone();
            let branch_name = branch.name.clone();
            let branch_current = branch.current;
            // 删除按钮（当前分支不可删），独立构造避免在 `.then` 闭包里移动 `cx`。
            let delete_el = if branch_current {
                None
            } else {
                Some(
                    gpui::div()
                        .id(ElementId::Name(
                            format!("git-branch-delete-{}", name).into(),
                        ))
                        .px_1()
                        .text_size(px(10.))
                        .text_color(rgb(secondary_text(theme)))
                        .cursor(CursorStyle::PointingHand)
                        .hover(|style| style.text_color(rgb(theme.red)))
                        .child("✕")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                root.git_confirm = Some(GitConfirmState {
                                    kind: GitConfirmKind::BranchDelete(delete_name.clone()),
                                });
                                cx.notify();
                            }),
                        )
                        .into_any_element(),
                )
            };
            // 重命名按钮（所有分支可用）。
            let rename_old = name.clone();
            let rename_el = gpui::div()
                .id(ElementId::Name(
                    format!("git-branch-rename-{}", name).into(),
                ))
                .px_1()
                .text_size(px(10.))
                .text_color(rgb(secondary_text(theme)))
                .cursor(CursorStyle::PointingHand)
                .hover(|style| style.text_color(rgb(theme.fg)))
                .child("✎")
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        open_rename_branch_prompt(root, rename_old.clone(), window, cx);
                    }),
                )
                .into_any_element();
            menu = menu.child(
                gpui::div()
                    .id(ElementId::Name(format!("git-branch-{branch_name}").into()))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_1()
                    .py_1()
                    .rounded(px(3.))
                    .text_size(px(11.))
                    .text_color(rgb(if branch_current {
                        theme.fg
                    } else {
                        secondary_text(theme)
                    }))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|style| style.bg(rgb(theme.surface)))
                    .child(if branch_current { "●" } else { " " })
                    .child(branch_name.clone())
                    .child(rename_el)
                    .children(delete_el)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                            if dirty && current_branch.as_deref() != Some(name.as_str()) {
                                root.git_confirm = Some(GitConfirmState {
                                    kind: GitConfirmKind::BranchSwitch(name.clone()),
                                });
                            } else {
                                run_action(root, GitAction::SwitchBranch(name.clone()), cx);
                            }
                        }),
                    ),
            );
        }
    }

    // 标签区标题 + 新建标签按钮（无标签也显示，便于创建）。
    menu = menu.child(
        gpui::div()
            .px_1()
            .pt_1()
            .flex()
            .items_center()
            .justify_between()
            .text_size(px(9.))
            .text_color(rgb(secondary_text(theme)))
            .child("标签")
            .child(
                gpui::div()
                    .id("git-tag-create")
                    .px_1()
                    .text_size(px(10.))
                    .text_color(rgb(theme.blue))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|style| style.text_color(rgb(theme.fg)))
                    .child("+ 新建")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|root, _, window, cx| {
                            open_create_tag_prompt(root, window, cx);
                        }),
                    )
                    .child(" ")
                    .child(
                        gpui::div()
                            .id("git-tag-create-annotated")
                            .px_1()
                            .text_size(px(10.))
                            .text_color(rgb(theme.blue))
                            .cursor(CursorStyle::PointingHand)
                            .hover(|style| style.text_color(rgb(theme.fg)))
                            .child("+ 注释")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|root, _, window, cx| {
                                    cx.stop_propagation();
                                    open_create_annotated_tag_prompt(root, window, cx);
                                }),
                            ),
                    ),
            ),
    );
    if root.git_panel.tags.is_empty() {
        menu = menu.child(
            gpui::div()
                .px_1()
                .py_1()
                .text_size(px(9.))
                .text_color(rgb(secondary_text(theme)))
                .child("（无标签）"),
        );
    } else {
        for tag in root.git_panel.tags.clone() {
            let name = tag.name.clone();
            let delete_name = tag.name.clone();
            menu = menu.child(
                gpui::div()
                    .id(ElementId::Name(format!("git-tag-{}", tag.name).into()))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_1()
                    .py_1()
                    .text_size(px(11.))
                    .text_color(rgb(secondary_text(theme)))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|style| style.bg(rgb(theme.surface)))
                    .child(" ")
                    .child(tag.name.clone())
                    .child(if tag.annotated { "·注释" } else { "" })
                    .child(
                        gpui::div()
                            .id(ElementId::Name(
                                format!("git-tag-delete-{}", tag.name).into(),
                            ))
                            .px_1()
                            .text_size(px(10.))
                            .text_color(rgb(secondary_text(theme)))
                            .cursor(CursorStyle::PointingHand)
                            .hover(|style| style.text_color(rgb(theme.red)))
                            .child("✕")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    root.git_confirm = Some(GitConfirmState {
                                        kind: GitConfirmKind::TagDelete(delete_name.clone()),
                                    });
                                    cx.notify();
                                }),
                            ),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                            run_action(root, GitAction::CheckoutTag(name.clone()), cx);
                        }),
                    ),
            );
        }
    }

    // 获取远程更新（存在上游分支才可用；fetch 只更新远程引用，不动工作区）。
    let upstream = root
        .git_panel
        .status
        .as_ref()
        .and_then(|status| status.branch.upstream.clone());
    if upstream.is_some() {
        menu = menu.child(remote_row(
            theme,
            "git-fetch",
            "获取远程更新（fetch）",
            "获取",
            GitAction::Fetch,
            cx,
        ));
        menu = menu.child(remote_row(
            theme,
            "git-pull",
            "拉取（pull · 仅快进）",
            "拉取",
            GitAction::Pull,
            cx,
        ));
        menu = menu.child(remote_row(
            theme,
            "git-push",
            "推送（push）",
            "推送",
            GitAction::Push,
            cx,
        ));
    } else if let Some(branch_name) = current_branch.clone() {
        // 无上游：提供「发布分支」建立 origin/<branch> 跟踪。
        menu = menu.child(remote_row(
            theme,
            "git-publish",
            "发布分支到 origin（无上游）",
            "发布",
            GitAction::PublishBranch(branch_name),
            cx,
        ));
    }

    menu.child(
        gpui::div()
            .flex()
            .items_center()
            .gap_1()
            .pt_1()
            .children(input)
            .children(Some({
                if can_create {
                    gpui::div()
                } else if !text.trim().is_empty() {
                    gpui::div()
                        .text_size(px(9.))
                        .text_color(rgb(theme.red))
                        .child("分支名含非法字符（空格 / .. / ~ ^ : * ? [ \\）")
                } else {
                    gpui::div()
                }
                .into_any_element()
            }))
            .child(
                gpui::div()
                    .px_2()
                    .py_1()
                    .rounded(px(3.))
                    .bg(rgb(if can_create {
                        theme.blue
                    } else {
                        theme.overlay
                    }))
                    .text_size(px(10.))
                    .text_color(rgb(if can_create {
                        theme.bg
                    } else {
                        secondary_text(theme)
                    }))
                    .cursor(if can_create {
                        CursorStyle::PointingHand
                    } else {
                        CursorStyle::Arrow
                    })
                    .child("新建并切换")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                            let name = branch_input_text(root, cx);
                            if !name.trim().is_empty() {
                                run_action(root, GitAction::CreateBranch(name), cx);
                            }
                        }),
                    ),
            ),
    )
    .into_any_element()
}

/// 更改视图：提交框 + 状态列表（带 +N/−M 徽章与行内操作）。
fn render_changes(root: &mut Root, cx: &mut gpui::Context<Root>) -> gpui::AnyElement {
    let theme = root.theme;
    let branch = root
        .git_panel
        .status
        .as_ref()
        .map(|status| branch_label(&status.branch))
        .unwrap_or_else(|| "未检测到仓库".to_string());
    let _ = branch;
    ensure_changes_filter(root, cx);
    let rows = current_rows(root, cx);
    let error = root.git_panel.error.clone();
    let loading = root.git_panel.loading;
    let numstat = root.git_panel.numstat.clone();

    ensure_commit_input(root, cx);
    let message = commit_message(root, cx);
    let staged_count = root
        .git_panel
        .status
        .as_ref()
        .map(|status| status.staged_count())
        .unwrap_or(0);
    let conflicts = root
        .git_panel
        .status
        .as_ref()
        .is_some_and(|status| status.has_conflicts());
    let staged_total = {
        let mut added = 0u32;
        let mut removed = 0u32;
        for row in &rows {
            if let GitRow::File {
                display, staged, ..
            } = row
                && *staged
                && let Some((a, r)) = numstat.get(display)
            {
                added += a;
                removed += r;
            }
        }
        (added, removed)
    };
    let can_commit =
        staged_count > 0 && !message.trim().is_empty() && !root.git_panel.busy && !conflicts;
    // 修补上次提交：只要有消息即可（amend 也可仅改提交信息）。
    let can_amend = !message.trim().is_empty() && !root.git_panel.busy && !conflicts;
    let dirty = has_dirty_tabs_under_repo(root, cx);

    // 多选（>1 个已跟踪文件）时浮出批量操作条。
    let batch_paths: Vec<String> = if root.git_panel.selected.len() > 1 {
        selected_files(root, cx)
            .into_iter()
            .filter_map(|(_, row)| match row {
                GitRow::File {
                    display, untracked, ..
                } if !untracked => Some(display),
                _ => None,
            })
            .collect()
    } else {
        Vec::new()
    };
    let batch_bar = (batch_paths.len() > 1).then(|| {
        let count = batch_paths.len();
        let stage_paths = batch_paths.clone();
        let discard_paths = batch_paths.clone();
        gpui::div()
            .flex_shrink_0()
            .px_2()
            .py_1()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .bg(gpui::rgba(theme.blue << 8 | 0x20))
            .border_b_1()
            .border_color(rgb(theme.overlay))
            .child(
                gpui::div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_size(px(11.))
                    .text_color(rgb(theme.fg))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(format!("已选 {count} 个文件")),
            )
            .child(
                gpui::div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        gpui::div()
                            .text_size(px(11.))
                            .text_color(rgb(theme.blue))
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.text_color(rgb(theme.fg)))
                            .child("全部暂存")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    run_action(root, GitAction::Stage(stage_paths.clone()), cx);
                                }),
                            ),
                    )
                    .child(
                        gpui::div()
                            .text_size(px(11.))
                            .text_color(rgb(theme.red))
                            .cursor(CursorStyle::PointingHand)
                            .hover(|s| s.text_color(rgb(theme.fg)))
                            .child("丢弃")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    root.git_confirm = Some(GitConfirmState {
                                        kind: GitConfirmKind::Discard(discard_paths.clone()),
                                    });
                                    window.focus(&root.modal_focus);
                                    cx.notify();
                                }),
                            ),
                    ),
            )
    });

    let mut staged_paths: Vec<String> = Vec::new();
    let mut unstaged_paths: Vec<String> = Vec::new();
    let mut untracked_paths: Vec<String> = Vec::new();
    for row in &rows {
        if let GitRow::File {
            display,
            staged,
            untracked,
            ..
        } = row
        {
            if *staged {
                staged_paths.push(display.clone());
            } else if *untracked {
                untracked_paths.push(display.clone());
            } else {
                unstaged_paths.push(display.clone());
            }
        }
    }

    let commit_box = gpui::div()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .border_b_1()
        .border_color(rgb(theme.overlay))
        .child(
            gpui::div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .min_w(px(0.))
                .child(
                    gpui::div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(px(11.))
                        .text_color(rgb(secondary_text(theme)))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(if staged_count == 0 {
                            "提交消息（先把要提交的文件加入暂存区）".to_string()
                        } else {
                            format!(
                                "已暂存 {staged_count} 个文件 · +{} −{}",
                                staged_total.0, staged_total.1
                            )
                        }),
                )
                .child(
                    gpui::div()
                        .flex_none()
                        .text_size(px(10.))
                        .text_color(rgb(secondary_text(theme)))
                        .child("⌘⏎ 提交"),
                ),
        )
        .child(
            gpui::div()
                // 固定高度 + 圆角边框：提交框是可编辑的多行 CodeEditor（根元素 size_full），
                // 若外层不给高度会塌成 0 高、既看不见也点不到；点一下同时聚焦编辑器。
                .h(px(76.))
                .w_full()
                .rounded(px(4.))
                .border_1()
                .border_color(rgb(theme.overlay))
                .bg(rgb(theme.code_bg))
                .overflow_hidden()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|root, _: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        if let Some(editor) = root.git_panel.commit_input.clone() {
                            editor.read(cx).focus(window);
                        }
                    }),
                )
                .children(root.git_panel.commit_input.clone()),
        )
        .child(
            gpui::div()
                .flex()
                .items_center()
                .justify_end()
                .gap_2()
                .child(
                    gpui::div()
                        .id("git-amend")
                        .px_2()
                        .py_1()
                        .rounded(px(4.))
                        .border_1()
                        .border_color(rgb(theme.overlay))
                        .text_color(rgb(if can_amend {
                            theme.fg
                        } else {
                            secondary_text(theme)
                        }))
                        .cursor(if can_amend {
                            CursorStyle::PointingHand
                        } else {
                            CursorStyle::Arrow
                        })
                        .when(!can_amend, |style| style.opacity(0.6))
                        .when(can_amend, |style| style.hover(|h| h.bg(rgb(theme.body_bg))))
                        .child("修补上次")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                                if !can_amend || root.git_panel.busy {
                                    return;
                                }
                                let message = commit_message(root, cx);
                                run_action(root, GitAction::AmendCommit(message), cx);
                            }),
                        ),
                )
                .child(
                    gpui::div()
                        .id("git-commit")
                        .px_2()
                        .py_1()
                        .rounded(px(4.))
                        .bg(if can_commit {
                            rgb(theme.blue)
                        } else {
                            rgb(theme.overlay)
                        })
                        .text_color(rgb(if can_commit {
                            theme.bg
                        } else {
                            secondary_text(theme)
                        }))
                        .cursor(if can_commit {
                            CursorStyle::PointingHand
                        } else {
                            CursorStyle::Arrow
                        })
                        .when(!can_commit, |style| style.opacity(0.6))
                        .when(can_commit, |style| {
                            style.hover(|h| h.bg(gpui::rgba(theme.blue << 8 | 0xE6)))
                        })
                        .child("提交")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                                if !can_commit || root.git_panel.busy {
                                    return;
                                }
                                let message = commit_message(root, cx);
                                run_action(root, GitAction::Commit(message), cx);
                            }),
                        ),
                ),
        );

    let has_entries = root
        .git_panel
        .status
        .as_ref()
        .is_some_and(|status| !status.entries.is_empty());
    let filter_bar = has_entries.then(|| {
        gpui::div()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(rgb(theme.overlay))
            .children(root.git_panel.changes_filter.clone())
    });

    let conflict_bar = conflicts.then(|| {
        gpui::div()
            .px_2()
            .py_1()
            .text_size(px(11.))
            .text_color(rgb(theme.red))
            .bg(rgb(theme.surface))
            .child("存在未解决的冲突：在编辑器解决后暂存，即可标记为已解决")
    });

    let dirty_bar = dirty.then(|| {
        gpui::div()
            .px_2()
            .py_1()
            .text_size(px(11.))
            .text_color(rgb(secondary_text(theme)))
            .bg(rgb(theme.surface))
            .child("有未保存的编辑：Git 将使用磁盘内容。")
    });

    let mut list = gpui::div()
        .id("git-panel-list")
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .track_scroll(&root.git_panel.scroll)
        .track_focus(&root.git_list_focus)
        .key_context("GitList")
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|root, _: &MouseDownEvent, window, _| {
                window.focus(&root.git_list_focus);
            }),
        );

    if let Some(error) = error {
        list = list.child(
            gpui::div()
                .p_3()
                .text_size(px(11.))
                .text_color(rgb(theme.red))
                .child(error),
        );
    } else if loading && root.git_panel.status.is_none() {
        list = list.child(
            gpui::div()
                .p_3()
                .text_size(px(11.))
                .text_color(rgb(secondary_text(theme)))
                .child("读取中…"),
        );
    } else if rows.is_empty() {
        // 过滤生效且无匹配时不能误报「工作区干净」。
        let filtering = root
            .git_panel
            .changes_filter
            .as_ref()
            .is_some_and(|input| !input.read(cx).content().trim().is_empty());
        list = list.child(empty_state(
            theme,
            if filtering { "⌕" } else { "✓" },
            if filtering {
                secondary_text(theme)
            } else {
                theme.green
            },
            if filtering {
                "没有匹配的文件"
            } else {
                "工作区干净"
            },
            if filtering {
                "换个关键词，或清除过滤"
            } else {
                "没有未提交的改动"
            },
        ));
    } else {
        for (index, row) in rows.into_iter().enumerate() {
            match row {
                GitRow::Group(label) => {
                    let is_untracked_group = label.starts_with("未跟踪");
                    let (label_text, all_staged) = if label.starts_with("已暂存") {
                        ("全部取消暂存", true)
                    } else {
                        ("全部暂存", false)
                    };
                    let paths = if all_staged {
                        staged_paths.clone()
                    } else if is_untracked_group {
                        untracked_paths.clone()
                    } else {
                        unstaged_paths.clone()
                    };
                    // 「更改」组额外提供「全部丢弃」（复用确认弹窗）。
                    let show_discard_all = !all_staged && !is_untracked_group && !paths.is_empty();
                    list = list.child(
                        gpui::div()
                            .px_2()
                            .pt_2()
                            .pb_1()
                            .text_size(px(11.))
                            .text_color(rgb(secondary_text(theme)))
                            .border_b_1()
                            .border_color(rgb(theme.overlay))
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .child(
                                gpui::div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(label),
                            )
                            .child({
                                let mut acts =
                                    gpui::div().flex().flex_none().items_center().gap_1();
                                let stage_paths = paths.clone();
                                acts = acts.child(
                                    gpui::div()
                                        .text_size(px(10.))
                                        .text_color(rgb(theme.blue))
                                        .cursor(CursorStyle::PointingHand)
                                        .hover(|style| style.text_color(rgb(theme.fg)))
                                        .child(label_text)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                                                let action = if all_staged {
                                                    GitAction::Unstage(stage_paths.clone())
                                                } else {
                                                    GitAction::Stage(stage_paths.clone())
                                                };
                                                run_action(root, action, cx);
                                            }),
                                        ),
                                );
                                if show_discard_all {
                                    let discard_paths = paths.clone();
                                    acts = acts.child(
                                        gpui::div()
                                            .text_size(px(10.))
                                            .text_color(rgb(theme.red))
                                            .cursor(CursorStyle::PointingHand)
                                            .hover(|style| style.text_color(rgb(theme.fg)))
                                            .child("全部丢弃")
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(
                                                    move |root, _: &MouseDownEvent, window, cx| {
                                                        root.git_confirm = Some(GitConfirmState {
                                                            kind: GitConfirmKind::Discard(
                                                                discard_paths.clone(),
                                                            ),
                                                        });
                                                        window.focus(&root.modal_focus);
                                                        cx.notify();
                                                    },
                                                ),
                                            ),
                                    );
                                }
                                acts
                            }),
                    );
                }
                GitRow::File {
                    abs,
                    display,
                    orig,
                    letter,
                    staged,
                    untracked,
                } => {
                    let color = status_color(letter, theme);
                    let selected = root.git_panel.selected.contains(&index);
                    let text = match &orig {
                        Some(orig) => format!("{orig} → {display}"),
                        None => display.clone(),
                    };
                    let stats = numstat.get(&display).copied();
                    let row_id = ElementId::Name(format!("git-row-{index}").into());
                    let path_for_diff = display.clone();
                    let title_for_diff = display.clone();
                    let abs_for_open = abs.clone();
                    list = list.child(
                        gpui::div()
                            .id(row_id)
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .px_2()
                            .py(px(4.))
                            .border_b_1()
                            .border_color(rgb(theme.overlay))
                            .cursor(CursorStyle::PointingHand)
                            .bg(if selected {
                                gpui::rgba(theme.blue << 8 | 0x2e)
                            } else {
                                rgb(theme.surface)
                            })
                            .hover(|style| style.bg(rgb(theme.body_bg)))
                            .group("git-row")
                            .child(
                                gpui::div()
                                    .w(px(14.))
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(color))
                                    .child(letter.to_string()),
                            )
                            .child(
                                gpui::div()
                                    .id(ElementId::Name(
                                        format!("git-row-path-{index}").into(),
                                    ))
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_size(px(12.))
                                    .text_color(rgb(theme.fg))
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .tooltip(nn_ui::simple_tooltip(text.clone(), theme))
                                    .child(text),
                            )
                            .children(stats.map(|(added, removed)| {
                                gpui::div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .flex_none()
                                    .text_size(px(10.))
                                    .child(
                                        gpui::div()
                                            .text_color(rgb(theme.green))
                                            .child(format!("+{added}")),
                                    )
                                    .child(
                                        gpui::div()
                                            .text_color(rgb(theme.red))
                                            .child(format!("−{removed}")),
                                    )
                            }))
                            .child({
                                // 行尾操作区：固定 46px 宽，默认半透明，悬停整行时变实（不回流）。
                                let path = path_for_diff.clone();
                                let stage_label = if staged { "取消暂存" } else { "暂存" };
                                let stage_glyph = if staged { "−" } else { "＋" };
                                let stage_color = if staged { secondary_text(theme) } else { theme.blue };
                                let menu_display = path_for_diff.clone();
                                let menu_abs = abs.clone();
                                let menu_staged = staged;
                                let menu_untracked = untracked;
                                let menu_index = index;
                                gpui::div()
                                    .flex_none()
                                    .w(px(46.))
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .gap_1()
                                    .opacity(0.4)
                                    .group_hover("git-row", |s| s.opacity(1.0))
                                    .child(
                                        gpui::div()
                                            .id(ElementId::Name(format!(
                                                "git-row-stage-{index}"
                                            )
                                            .into()))
                                            .w(px(20.))
                                            .h(px(20.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded(px(3.))
                                            .text_size(px(12.))
                                            .text_color(rgb(stage_color))
                                            .cursor(CursorStyle::PointingHand)
                                            .hover(|s| s.bg(rgb(theme.body_bg)))
                                            .tooltip(nn_ui::simple_tooltip(stage_label, theme))
                                            .child(stage_glyph)
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(
                                                    move |root, _: &MouseDownEvent, _window, cx| {
                                                        cx.stop_propagation();
                                                        let action = if staged {
                                                            GitAction::Unstage(vec![path.clone()])
                                                        } else {
                                                            GitAction::Stage(vec![path.clone()])
                                                        };
                                                        run_action(root, action, cx);
                                                    },
                                                ),
                                            ),
                                    )
                                    .child(
                                        gpui::div()
                                            .id(ElementId::Name(format!(
                                                "git-row-more-{index}"
                                            )
                                            .into()))
                                            .w(px(20.))
                                            .h(px(20.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded(px(3.))
                                            .text_size(px(12.))
                                            .text_color(rgb(secondary_text(theme)))
                                            .cursor(CursorStyle::PointingHand)
                                            .hover(|s| s.text_color(rgb(theme.fg)))
                                            .tooltip(nn_ui::simple_tooltip("更多操作", theme))
                                            .child("⋯")
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(
                                                    move |root, event: &MouseDownEvent, window, cx| {
                                                        cx.stop_propagation();
                                                        select_row(root, menu_index, false, false, cx);
                                                        open_git_row_menu(
                                                            root,
                                                            event.position,
                                                            menu_display.clone(),
                                                            menu_abs.clone(),
                                                            menu_staged,
                                                            menu_untracked,
                                                            menu_index,
                                                            window,
                                                            cx,
                                                        );
                                                    },
                                                ),
                                            ),
                                    )
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |root, event: &MouseDownEvent, _, cx| {
                                    // 按住 Ctrl / Shift 时只更新多选，不打开 diff（否则无法框选批量操作）。
                                    let multi = event.modifiers.shift || event.modifiers.control;
                                    select_row(
                                        root,
                                        index,
                                        event.modifiers.shift,
                                        event.modifiers.control,
                                        cx,
                                    );
                                    if multi {
                                        return;
                                    }
                                    if untracked {
                                        // 未跟踪文件没有 HEAD 差异：直接在编辑区打开。
                                        let _ = root.open_path(abs_for_open.clone(), cx);
                                    } else {
                                        open_worktree_diff_editor(
                                            root,
                                            title_for_diff.clone(),
                                            vec![path_for_diff.clone()],
                                            staged,
                                            false,
                                            cx,
                                        );
                                    }
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |root, event: &MouseDownEvent, window, cx| {
                                    select_row(root, index, false, false, cx);
                                    open_git_row_menu(
                                        root,
                                        event.position,
                                        display.clone(),
                                        abs.clone(),
                                        staged,
                                        untracked,
                                        index,
                                        window,
                                        cx,
                                    );
                                }),
                            ),
                    );
                }
            }
        }
    }

    gpui::div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .child(commit_box)
        .children(filter_bar)
        .children(conflict_bar)
        .children(dirty_bar)
        .children(batch_bar)
        .child(list)
        .into_any_element()
}

/// 历史视图：最近提交列表，点击查看该提交 diff。
/// 当前过滤后的历史条目（关键字匹配主题 / 作者 / 短哈希，大小写不敏感）。
pub(super) fn filtered_log(root: &Root, cx: &mut gpui::Context<Root>) -> Vec<LogEntry> {
    let query = root
        .git_panel
        .history_filter
        .as_ref()
        .map(|input| input.read(cx).content())
        .unwrap_or_default()
        .to_lowercase();
    root.git_panel
        .log
        .iter()
        .filter(|entry| {
            if query.is_empty() {
                return true;
            }
            entry.subject.to_lowercase().contains(&query)
                || entry.author_name.to_lowercase().contains(&query)
                || entry.short_id.to_lowercase().contains(&query)
        })
        .cloned()
        .collect()
}

/// 计算某条历史在滚动容器里的**子元素下标**（`ScrollHandle::scroll_to_item` 按直接子元素计）。
///
/// 列表直接子元素顺序 = [过滤框(可选)] + 每条记录前的「日期分组头」(按需) + 记录行本身，
/// 末尾可能还有「加载更多」按钮（不影响前面下标）。这里用与渲染循环**同一份**数据
/// （过滤后的 entries + `day_label`）复算，避免映射与渲染漂移。
fn history_row_child_index(
    entries: &[LogEntry],
    filter_present: bool,
    selected: usize,
) -> Option<usize> {
    if selected >= entries.len() {
        return None;
    }
    let mut child = if filter_present { 1 } else { 0 };
    let mut last_day: Option<String> = None;
    for (i, entry) in entries.iter().enumerate() {
        let day = day_label(&entry.author_date_iso);
        if last_day.as_deref() != Some(day.as_str()) {
            last_day = Some(day);
            child += 1; // 日期分组头
        }
        if i == selected {
            return Some(child);
        }
        child += 1; // 记录行
    }
    None
}

/// 当前选中历史行在滚动容器里的子元素下标（供键盘上下滚动入视野用）。
pub(super) fn history_selected_child_index(
    root: &Root,
    cx: &mut gpui::Context<Root>,
) -> Option<usize> {
    let selected = root.git_panel.history_selected?;
    let entries = filtered_log(root, cx);
    // 过滤框存在当且仅当：过滤词输入框已创建，或列表非空（渲染时会补建）。
    let filter_present = root.git_panel.history_filter.is_some() || !root.git_panel.log.is_empty();
    history_row_child_index(&entries, filter_present, selected)
}

fn render_history(root: &mut Root, cx: &mut gpui::Context<Root>) -> gpui::AnyElement {
    if root.git_panel.commit_detail.is_some() {
        return render_commit_detail(root, cx);
    }
    let theme = root.theme;
    let loading = root.git_panel.log_loading;
    let all = root.git_panel.log.clone();
    let entries = if root.git_panel.history_filter.is_some() {
        filtered_log(root, cx)
    } else {
        all.clone()
    };

    // 过滤输入（有提交时显示）。
    let mut list = gpui::div()
        .id("git-history")
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .track_scroll(&root.git_panel.history_scroll)
        .track_focus(&root.git_list_focus)
        .key_context("GitList")
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|root, _: &MouseDownEvent, window, _| {
                window.focus(&root.git_list_focus);
            }),
        );

    if let Some(path) = root.git_panel.history_path.clone() {
        list = list.child(
            gpui::div()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .bg(rgb(theme.body_bg))
                .text_size(px(11.))
                .text_color(rgb(theme.muted))
                .child(format!("文件历史：{path}"))
                .child(
                    gpui::div()
                        .id("git-history-clear")
                        .px_1()
                        .rounded(px(3.))
                        .cursor(CursorStyle::PointingHand)
                        .text_color(rgb(theme.blue))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                                root.git_panel.history_path = None;
                                root.git_panel.log.clear();
                                fetch_log(root, cx);
                            }),
                        )
                        .child("× 全部历史"),
                ),
        );
    }

    if !all.is_empty() && root.git_panel.history_filter.is_none() {
        let filter = cx.new(|cx| {
            let mut input = TextInput::new("过滤提交（主题 / 作者 / 哈希）", cx);
            input.set_theme(theme, cx);
            input
        });
        let sub = cx.subscribe(
            &filter,
            |root: &mut Root, _, _: &nn_ui::text_input::TextInputChanged, cx| {
                root.git_panel.history_selected = None;
                cx.notify();
            },
        );
        root.git_panel.history_filter = Some(filter.clone());
        root.git_panel.filter_subs.push(sub);
        list = list.child(gpui::div().flex_shrink_0().px_2().pt_2().child(filter));
    } else if let Some(filter) = root.git_panel.history_filter.clone() {
        list = list.child(gpui::div().flex_shrink_0().px_2().pt_2().child(filter));
    }

    if loading && all.is_empty() {
        list = list.child(
            gpui::div()
                .p_3()
                .text_size(px(11.))
                .text_color(rgb(secondary_text(theme)))
                .child("读取历史…"),
        );
    } else if entries.is_empty() {
        list = list.child(empty_state(
            theme,
            "○",
            secondary_text(theme),
            if all.is_empty() {
                "暂无提交"
            } else {
                "没有匹配的提交"
            },
            if all.is_empty() {
                "这个仓库还没有历史记录"
            } else {
                "换个关键词试试"
            },
        ));
    } else {
        let mut last_day: Option<String> = None;
        for (index, entry) in entries.iter().enumerate() {
            let day = day_label(&entry.author_date_iso);
            if last_day.as_deref() != Some(day.as_str()) {
                last_day = Some(day.clone());
                list = list.child(
                    gpui::div()
                        .flex_shrink_0()
                        .px_2()
                        .pt_2()
                        .pb_1()
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(secondary_text(theme)))
                        .border_b_1()
                        .border_color(rgb(theme.overlay))
                        .child(day),
                );
            }
            let selected = root
                .git_panel
                .history_selected
                .is_some_and(|sel| sel == index);
            let entry_for_detail = entry.clone();
            let subject = entry.subject.clone();
            let subject_for_menu = entry.subject.clone();
            let id_for_menu = entry.id.clone();
            let refs = entry.refs.clone();
            // 主题行前缀：最多两枚 ref 徽章，其余收进「+N」。
            let mut chips = gpui::div().flex().items_start().gap_1().flex_none();
            for r in refs.iter().take(2) {
                let (label, is_head, is_tag) = ref_display(r);
                let color = if is_head {
                    theme.blue
                } else if is_tag {
                    theme.green
                } else {
                    secondary_text(theme)
                };
                chips = chips.child(
                    gpui::div()
                        .flex_none()
                        .max_w(px(84.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .px_1()
                        .rounded(px(3.))
                        .text_size(px(10.))
                        .bg(rgb(theme.body_bg))
                        .text_color(rgb(color))
                        .child(label.to_string()),
                );
            }
            if refs.len() > 2 {
                chips = chips.child(
                    gpui::div()
                        .flex_none()
                        .text_size(px(10.))
                        .text_color(rgb(secondary_text(theme)))
                        .child(format!("+{}", refs.len() - 2)),
                );
            }
            // 悬浮提示：全文主题 + 作者 + 完整时间 + 全部 ref + 右键操作指引（可发现性兜底）。
            let mut tip = format!(
                "{} · {}",
                entry.author_name,
                format_datetime(&entry.author_date_iso)
            );
            if !refs.is_empty() {
                tip.push('\n');
                tip.push_str(&refs.join("  "));
            }
            tip.push_str("\n右键查看操作菜单");
            list = list.child(
                gpui::div()
                    .id(ElementId::Name(format!("git-log-{}", entry.id).into()))
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .gap(px(2.))
                    .min_w(px(0.))
                    .overflow_hidden()
                    .px_2()
                    .py(px(4.))
                    .border_b_1()
                    .border_color(rgb(theme.overlay))
                    .cursor(CursorStyle::PointingHand)
                    .bg(if selected {
                        gpui::rgba(theme.blue << 8 | 0x33)
                    } else {
                        rgb(theme.surface)
                    })
                    // 选中行悬停时保留蓝色选中底，避免「一悬停选中态就消失」。
                    .hover(move |style| {
                        style.bg(if selected {
                            gpui::rgba(theme.blue << 8 | 0x4d)
                        } else {
                            rgb(theme.body_bg)
                        })
                    })
                    // 第一行：ref 徽章前缀 + 提交主题（两行封顶、超长省略号，绝不字中截断）。
                    .child(
                        gpui::div()
                            .flex()
                            .items_start()
                            .gap_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .child(chips)
                            .child(
                                gpui::div()
                                    .id(ElementId::Name(
                                        format!("git-log-subject-{}", entry.id).into(),
                                    ))
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_size(px(13.))
                                    .text_color(rgb(theme.fg))
                                    .line_clamp(2)
                                    .text_ellipsis()
                                    .tooltip(nn_ui::simple_tooltip(tip, theme))
                                    .child(subject),
                            ),
                    )
                    // 第二行：短哈希 · 作者/时间 + 行数增减（作者·时间为唯一可伸缩项）。
                    .child(
                        gpui::div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .child(
                                gpui::div()
                                    .id(ElementId::Name(
                                        format!("git-log-hash-{}", entry.id).into(),
                                    ))
                                    .flex_none()
                                    .text_size(px(11.))
                                    .text_color(rgb(secondary_text(theme)))
                                    .whitespace_nowrap()
                                    .tooltip(nn_ui::simple_tooltip(entry.short_id.clone(), theme))
                                    .child(entry.short_id.clone()),
                            )
                            .child(
                                gpui::div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_size(px(11.))
                                    .text_color(rgb(secondary_text(theme)))
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(format!(
                                        "{} · {}",
                                        entry.author_name,
                                        short_time(&entry.author_date_iso)
                                    )),
                            )
                            .children((entry.added > 0).then(|| {
                                gpui::div()
                                    .flex_none()
                                    .text_size(px(11.))
                                    .text_color(rgb(theme.green))
                                    .child(format!("+{}", entry.added))
                            }))
                            .children((entry.removed > 0).then(|| {
                                gpui::div()
                                    .flex_none()
                                    .text_size(px(11.))
                                    .text_color(rgb(theme.red))
                                    .child(format!("−{}", entry.removed))
                            })),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                            root.git_panel.history_selected = Some(index);
                            open_commit_detail(root, entry_for_detail.clone(), cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |root, event: &MouseDownEvent, window, cx| {
                            root.git_panel.history_selected = Some(index);
                            open_commit_menu(
                                root,
                                event.position,
                                id_for_menu.clone(),
                                subject_for_menu.clone(),
                                window,
                                cx,
                            );
                        }),
                    ),
            );
        }
    }

    let total = root.git_panel.log.len();
    let limit = root.git_panel.log_limit;
    if !loading && total >= limit && limit < 500 {
        list = list.child(
            gpui::div()
                .flex_shrink_0()
                .px_2()
                .py_2()
                .flex()
                .justify_center()
                .child(
                    gpui::div()
                        .id("git-load-more")
                        .px_2()
                        .py_1()
                        .rounded(px(4.))
                        .border_1()
                        .border_color(rgb(theme.overlay))
                        .text_size(px(11.))
                        .text_color(rgb(secondary_text(theme)))
                        .cursor(CursorStyle::PointingHand)
                        .hover(|style| style.text_color(rgb(theme.fg)))
                        .child(format!("加载更多（已显示 {total}）"))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                                load_more_history(root, cx);
                            }),
                        ),
                ),
        );
    }

    list.into_any_element()
}

/// 存储视图：保存当前改动到 stash + stash 列表（恢复）。
fn render_stash(root: &mut Root, cx: &mut gpui::Context<Root>) -> gpui::AnyElement {
    let theme = root.theme;
    let stashes = root.git_panel.stashes.clone();
    let mut list = gpui::div()
        .id("git-stash")
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .track_scroll(&root.git_panel.stash_scroll);

    let include_untracked = root.git_panel.stash_include_untracked;
    let clean = root
        .git_panel
        .status
        .as_ref()
        .is_some_and(|s| s.staged_count() + s.unstaged_count() + s.untracked_count() == 0);
    list = list.child(
        gpui::div()
            .flex_shrink_0()
            .p_2()
            .border_b_1()
            .border_color(rgb(theme.overlay))
            .flex()
            .flex_col()
            .gap_1()
            .child(
                gpui::div()
                    .id("git-stash-push")
                    .px_2()
                    .py_1()
                    .rounded(px(4.))
                    .bg(if clean {
                        rgb(theme.overlay)
                    } else {
                        rgb(theme.blue)
                    })
                    .text_size(px(11.))
                    .text_color(rgb(if clean {
                        secondary_text(theme)
                    } else {
                        theme.bg
                    }))
                    .cursor(if clean {
                        CursorStyle::Arrow
                    } else {
                        CursorStyle::PointingHand
                    })
                    .when(!clean, |s| {
                        s.hover(|h| h.bg(gpui::rgba(theme.blue << 8 | 0xE6)))
                    })
                    .flex()
                    .justify_center()
                    .child(if clean {
                        "工作区干净，无需保存"
                    } else {
                        "保存当前改动到 stash"
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                            if clean {
                                return;
                            }
                            run_action(
                                root,
                                GitAction::StashPush {
                                    message: None,
                                    include_untracked: root.git_panel.stash_include_untracked,
                                },
                                cx,
                            );
                        }),
                    ),
            )
            .child(
                gpui::div()
                    .id("git-stash-include-untracked")
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_size(px(10.))
                    .text_color(rgb(secondary_text(theme)))
                    .cursor(CursorStyle::PointingHand)
                    .child(if include_untracked { "☑" } else { "☐" })
                    .child("含未跟踪文件（-u）")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|root, _: &MouseDownEvent, _, cx| {
                            root.git_panel.stash_include_untracked =
                                !root.git_panel.stash_include_untracked;
                            cx.notify();
                        }),
                    ),
            ),
    );

    if stashes.is_empty() {
        list = list.child(empty_state(
            theme,
            "⌥",
            secondary_text(theme),
            "没有 stash 记录",
            "把当前改动保存到 stash 以便稍后恢复",
        ));
    } else {
        for entry in stashes {
            let selector = entry.selector.clone();
            let selector_apply = selector.clone();
            let message = entry.message.clone();
            let message_for_tip = message.clone();
            list = list.child(
                gpui::div()
                    .id(ElementId::Name(
                        format!("git-stash-{}", entry.selector).into(),
                    ))
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .gap(px(4.))
                    .px_2()
                    .py(px(5.))
                    .border_b_1()
                    .border_color(rgb(theme.overlay))
                    // 第一行：stash 消息独占整行，四个操作不再挤压它。
                    .child(
                        gpui::div()
                            .id(ElementId::Name(
                                format!("git-stash-msg-{}", entry.selector).into(),
                            ))
                            .text_size(px(12.))
                            .text_color(rgb(theme.fg))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .tooltip(nn_ui::simple_tooltip(message_for_tip, theme))
                            .child(message),
                    )
                    // 第二行：selector · 相对时间（左，可伸缩）+ 操作按钮（右，紧凑）。
                    .child(
                        gpui::div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .child(
                                gpui::div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_size(px(10.))
                                    .text_color(rgb(secondary_text(theme)))
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(format!("{} · {}", entry.selector, entry.relative_time)),
                            )
                            .child(
                                gpui::div()
                                    .flex_none()
                                    .px_1()
                                    .py(px(1.))
                                    .rounded(px(3.))
                                    .border_1()
                                    .border_color(rgb(theme.overlay))
                                    .text_size(px(10.))
                                    .text_color(rgb(theme.blue))
                                    .cursor(CursorStyle::PointingHand)
                                    .hover(|style| style.bg(rgb(theme.body_bg)))
                                    .child("应用")
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                                            run_action(
                                                root,
                                                GitAction::StashApply(selector_apply.clone()),
                                                cx,
                                            );
                                        }),
                                    ),
                            )
                            .child({
                                // ⋯：预览 / 恢复 / 删除 收进菜单，「应用」作为常驻主操作留在行内。
                                let menu_selector = selector.clone();
                                gpui::div()
                                    .id(ElementId::Name(
                                        format!("git-stash-more-{}", entry.selector).into(),
                                    ))
                                    .flex_none()
                                    .w(px(20.))
                                    .h(px(20.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(3.))
                                    .text_size(px(12.))
                                    .text_color(rgb(secondary_text(theme)))
                                    .cursor(CursorStyle::PointingHand)
                                    .hover(|style| {
                                        style.bg(rgb(theme.body_bg)).text_color(rgb(theme.fg))
                                    })
                                    .tooltip(nn_ui::simple_tooltip("更多操作", theme))
                                    .child("⋯")
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(
                                            move |root, event: &MouseDownEvent, window, cx| {
                                                cx.stop_propagation();
                                                open_stash_menu(
                                                    root,
                                                    event.position,
                                                    menu_selector.clone(),
                                                    window,
                                                    cx,
                                                );
                                            },
                                        ),
                                    )
                            }),
                    ),
            );
        }
    }

    list.into_any_element()
}

/// 提交详情：元信息 + 改动文件列表（点击文件打开只读 diff 标签）。
fn render_commit_detail(root: &mut Root, cx: &mut gpui::Context<Root>) -> gpui::AnyElement {
    let theme = root.theme;
    let Some(detail) = root.git_panel.commit_detail.as_ref() else {
        return gpui::div().into_any_element();
    };
    let entry = detail.entry.clone();
    let subject_for_copy = entry.subject.clone();
    let author_for_copy = entry.author_name.clone();
    let hash_for_create = entry.id.clone();
    let files = detail.files.clone();
    let loading = detail.loading;
    let error = detail.error.clone();
    let scroll = detail.scroll.clone();

    let header = gpui::div()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .bg(rgb(theme.body_bg))
        .border_b_1()
        .border_color(rgb(theme.overlay))
        .child(
            gpui::div()
                .flex()
                .items_center()
                .gap_2()
                .child(icon_button(
                    theme,
                    "git-detail-back",
                    "‹",
                    cx,
                    |root, _, cx| {
                        root.git_panel.commit_detail = None;
                        cx.notify();
                    },
                ))
                .child(
                    gpui::div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_size(px(12.))
                        .text_color(rgb(theme.fg))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(entry.subject.clone()),
                ),
        )
        .child(
            gpui::div().flex().gap_1().children([
                gpui::div()
                    .text_size(px(10.))
                    .text_color(rgb(secondary_text(theme)))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|style| style.text_color(rgb(theme.fg)))
                    .child("⧉ 主题")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                subject_for_copy.clone(),
                            ));
                            root.git_panel.footer = Some("已复制提交主题".into());
                            cx.notify();
                        }),
                    ),
                gpui::div()
                    .text_size(px(10.))
                    .text_color(rgb(secondary_text(theme)))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|style| style.text_color(rgb(theme.fg)))
                    .child("⧉ 作者")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                author_for_copy.clone(),
                            ));
                            root.git_panel.footer = Some("已复制作者".into());
                            cx.notify();
                        }),
                    ),
                gpui::div()
                    .text_size(px(10.))
                    .text_color(rgb(theme.blue))
                    .cursor(CursorStyle::PointingHand)
                    .hover(|style| style.text_color(rgb(theme.fg)))
                    .child("＋ 建分支")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                            open_create_branch_at_prompt(root, hash_for_create.clone(), window, cx);
                        }),
                    ),
            ]),
        )
        .child(
            gpui::div()
                .text_size(px(10.))
                .text_color(rgb(secondary_text(theme)))
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .child(format!(
                    "{} · {} {} · +{} −{}",
                    entry.short_id,
                    entry.author_name,
                    format_datetime(&entry.author_date_iso),
                    entry.added,
                    entry.removed
                )),
        )
        .children((!entry.refs.is_empty()).then(|| {
            gpui::div()
                .flex()
                .gap_1()
                .min_w(px(0.))
                .overflow_hidden()
                .children(entry.refs.iter().map(|r| {
                    gpui::div()
                        .flex_none()
                        .max_w(px(160.))
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .px_1()
                        .rounded(px(3.))
                        .bg(rgb(theme.surface))
                        .text_size(px(9.))
                        .text_color(rgb(secondary_text(theme)))
                        .child(r.clone())
                }))
        }));

    let mut list = gpui::div()
        .id("git-commit-files")
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .track_scroll(&scroll)
        .track_focus(&root.git_list_focus)
        .key_context("GitList")
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|root, _: &MouseDownEvent, window, _| {
                window.focus(&root.git_list_focus);
            }),
        );

    if loading {
        list = list.child(
            gpui::div()
                .p_3()
                .text_size(px(11.))
                .text_color(rgb(secondary_text(theme)))
                .child("读取改动文件…"),
        );
    } else if let Some(error) = error {
        list = list.child(
            gpui::div()
                .p_3()
                .text_size(px(11.))
                .text_color(rgb(theme.red))
                .child(error),
        );
    } else if files.is_empty() {
        list = list.child(
            gpui::div()
                .p_3()
                .text_size(px(11.))
                .text_color(rgb(secondary_text(theme)))
                .child("该提交没有文本改动（可能是合并或二进制）"),
        );
    } else {
        let hash = entry.id.clone();
        let short = entry.short_id.clone();
        for file in files {
            let path = file.path.display().to_string();
            let added = file.added();
            let removed = file.removed();
            let binary = file.binary;
            let hash = hash.clone();
            let short = short.clone();
            let path_for_open = path.clone();
            list = list.child(
                gpui::div()
                    .id(ElementId::Name(format!("git-commit-file-{path}").into()))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .cursor(CursorStyle::PointingHand)
                    .hover(|style| style.bg(rgb(theme.body_bg)))
                    .child(
                        gpui::div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(11.))
                            .text_color(rgb(theme.fg))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(path),
                    )
                    .child(
                        gpui::div()
                            .text_size(px(10.))
                            .text_color(rgb(secondary_text(theme)))
                            .child(if binary {
                                "二进制".to_string()
                            } else {
                                format!("+{added} −{removed}")
                            }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                            open_commit_file_diff(
                                root,
                                hash.clone(),
                                short.clone(),
                                path_for_open.clone(),
                                cx,
                            );
                        }),
                    ),
            );
        }
    }

    gpui::div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .child(header)
        .child(list)
        .into_any_element()
}

/// 差异视图：只读统一 diff（+ 绿 / − 红），最多显示 5000 行。
fn render_diff(root: &mut Root, cx: &mut gpui::Context<Root>) -> gpui::AnyElement {
    let theme = root.theme;
    let (title, loading, error, files, scroll, worktree_staged) = {
        let diff = root.git_panel.diff.as_ref().expect("diff view");
        (
            diff.title.clone(),
            diff.loading,
            diff.error.clone(),
            diff.files.clone(),
            diff.scroll.clone(),
            // 只有工作区 / 暂存区的 diff 可逐块暂存；提交 diff 只读。
            matches!(diff.kind, DiffKind::Worktree).then_some(diff.staged),
        )
    };

    let sel_lines = root.git_panel.selected_lines;
    let mut list = gpui::div()
        .id("git-diff")
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .track_scroll(&scroll);

    let ignore = root.git_panel.diff_ignore_whitespace;
    let wrap = root.git_panel.diff_wrap;
    list = list.child(
        gpui::div()
            .px_2()
            .py_1()
            .flex()
            .items_center()
            .justify_between()
            .text_size(px(11.))
            .text_color(rgb(secondary_text(theme)))
            .bg(rgb(theme.body_bg))
            .child(
                gpui::div()
                    .flex_1()
                    .min_w(px(0.))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(title),
            )
            .child(
                gpui::div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        gpui::div()
                            .h(px(20.))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .rounded(px(4.))
                            .border_1()
                            .border_color(if wrap {
                                rgb(theme.blue)
                            } else {
                                rgb(theme.overlay)
                            })
                            .bg(if wrap {
                                gpui::rgba(theme.blue << 8 | 0x30)
                            } else {
                                rgb(theme.surface)
                            })
                            .text_size(px(11.))
                            .text_color(if wrap {
                                rgb(theme.blue)
                            } else {
                                rgb(secondary_text(theme))
                            })
                            .cursor(CursorStyle::PointingHand)
                            .child("换行")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|root, _: &MouseDownEvent, _, cx| {
                                    toggle_diff_wrap(root, cx);
                                }),
                            ),
                    )
                    .child(
                        gpui::div()
                            .h(px(20.))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .rounded(px(4.))
                            .border_1()
                            .border_color(if ignore {
                                rgb(theme.blue)
                            } else {
                                rgb(theme.overlay)
                            })
                            .bg(if ignore {
                                gpui::rgba(theme.blue << 8 | 0x30)
                            } else {
                                rgb(theme.surface)
                            })
                            .text_size(px(11.))
                            .text_color(if ignore {
                                rgb(theme.blue)
                            } else {
                                rgb(secondary_text(theme))
                            })
                            .cursor(CursorStyle::PointingHand)
                            .child("忽略空白")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|root, _: &MouseDownEvent, _, cx| {
                                    toggle_diff_whitespace(root, cx);
                                }),
                            ),
                    )
                    .child(
                        gpui::div()
                            .h(px(20.))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .rounded(px(4.))
                            .border_1()
                            .border_color(rgb(theme.overlay))
                            .text_size(px(11.))
                            .text_color(rgb(secondary_text(theme)))
                            .cursor(CursorStyle::PointingHand)
                            .hover(|style| style.bg(rgb(theme.body_bg)).text_color(rgb(theme.fg)))
                            .child("⧉ 复制")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|root, _: &MouseDownEvent, _, cx| {
                                    let text = root
                                        .git_panel
                                        .diff
                                        .as_ref()
                                        .map(|diff| {
                                            diff.files
                                                .iter()
                                                .map(render_diff_text)
                                                .collect::<Vec<_>>()
                                                .join("\n")
                                        })
                                        .unwrap_or_default();
                                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                                    root.git_panel.footer = Some("已复制差异".into());
                                    cx.notify();
                                }),
                            ),
                    ),
            ),
    );

    if loading {
        list = list.child(
            gpui::div()
                .p_3()
                .text_size(px(11.))
                .text_color(rgb(secondary_text(theme)))
                .child("读取差异…"),
        );
    } else if let Some(error) = error {
        list = list.child(
            gpui::div()
                .p_3()
                .text_size(px(11.))
                .text_color(rgb(theme.red))
                .child(error),
        );
    } else if files.is_empty() {
        list = list.child(
            gpui::div()
                .p_3()
                .text_size(px(11.))
                .text_color(rgb(secondary_text(theme)))
                .child("没有可显示的差异（二进制或未改动）"),
        );
    } else {
        let mut shown = 0usize;
        'files: for (file_index, file) in files.iter().enumerate() {
            list = list.child(
                gpui::div()
                    .flex_shrink_0()
                    .px_2()
                    .py_1()
                    .text_size(px(11.))
                    .text_color(rgb(theme.blue))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(file.path.display().to_string()),
            );
            for (hunk_index, hunk) in file.hunks.iter().enumerate() {
                // hunk 头 + 逐块暂存 / 取消暂存（仅工作区 / 暂存区 diff）。
                let mut hunk_header = gpui::div()
                    .flex_shrink_0()
                    .px_2()
                    .py_1()
                    .flex()
                    .items_center()
                    .justify_between()
                    .bg(rgb(theme.body_bg))
                    .text_size(px(10.))
                    .text_color(rgb(secondary_text(theme)))
                    .child(format!(
                        "@@ -{},{} +{},{} @@",
                        hunk.old_start,
                        hunk.lines
                            .iter()
                            .filter(|l| l.tag != nn_git::DiffTag::Insert)
                            .count(),
                        hunk.new_start,
                        hunk.lines
                            .iter()
                            .filter(|l| l.tag != nn_git::DiffTag::Delete)
                            .count(),
                    ));
                if let Some(staged) = worktree_staged
                    && let Some(patch) = nn_git::hunk_patch(file, hunk)
                {
                    let reverse = staged;
                    let label = if reverse {
                        "取消暂存此块"
                    } else {
                        "暂存此块"
                    };
                    let patch_for = patch.clone();
                    hunk_header = hunk_header.child(
                        gpui::div()
                            .id(ElementId::Name(
                                format!(
                                    "git-hunk-{}-{}-{hunk_index}",
                                    file.path.display(),
                                    hunk.old_start
                                )
                                .into(),
                            ))
                            .px_1()
                            .rounded(px(3.))
                            .border_1()
                            .border_color(rgb(theme.overlay))
                            .text_color(rgb(theme.blue))
                            .cursor(CursorStyle::PointingHand)
                            .child(label)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                                    run_action(
                                        root,
                                        GitAction::ApplyHunk {
                                            patch: patch_for.clone(),
                                            reverse,
                                        },
                                        cx,
                                    );
                                }),
                            ),
                    );
                }
                list = list.child(hunk_header);
                // 「暂存所选行」按钮：仅当当前 hunk 与选中区间一致且含改动行时出现。
                if let Some(staged) = worktree_staged
                    && let Some((sf, sh, s, e)) = sel_lines
                    && sf == file_index
                    && sh == hunk_index
                    && let Some(patch) = nn_git::lines_patch(file, hunk, s, e)
                {
                    let reverse = staged;
                    let patch_for = patch.clone();
                    list = list.child(
                        gpui::div().px_2().py_1().flex().justify_end().child(
                            gpui::div()
                                .id(ElementId::Name(
                                    format!("git-line-stage-{file_index}-{hunk_index}").into(),
                                ))
                                .px_2()
                                .py_1()
                                .rounded(px(4.))
                                .bg(rgb(theme.blue))
                                .text_color(rgb(theme.bg))
                                .cursor(CursorStyle::PointingHand)
                                .hover(|style| style.bg(gpui::rgba(theme.blue << 8 | 0xE6)))
                                .child(if reverse {
                                    "取消暂存所选行"
                                } else {
                                    "暂存所选行"
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                                        run_action(
                                            root,
                                            GitAction::ApplyHunk {
                                                patch: patch_for.clone(),
                                                reverse,
                                            },
                                            cx,
                                        );
                                    }),
                                ),
                        ),
                    );
                }
                for (line_index, line) in hunk.lines.iter().enumerate() {
                    if shown >= 5000 {
                        list = list.child(
                            gpui::div()
                                .px_2()
                                .py_1()
                                .text_size(px(10.))
                                .text_color(rgb(secondary_text(theme)))
                                .child("…差异过长，已截断"),
                        );
                        break 'files;
                    }
                    shown += 1;
                    let (sign, fg, bg) = match line.tag {
                        nn_git::DiffTag::Insert => ("+", theme.green, (theme.green << 8) | 0x1f),
                        nn_git::DiffTag::Delete => ("-", theme.red, (theme.red << 8) | 0x1f),
                        nn_git::DiffTag::Binary => ("·", secondary_text(theme), theme.body_bg),
                        nn_git::DiffTag::Equal => (" ", theme.fg, theme.surface),
                    };
                    let in_sel = sel_lines.is_some_and(|(sf, sh, s, e)| {
                        sf == file_index && sh == hunk_index && line_index >= s && line_index <= e
                    });
                    // Alt+点击跳转：把该行对应到工作区文件的行号（1 起）。
                    let jump = line
                        .new_line
                        .map(|n| (file.path.clone(), n))
                        .zip(root.git_panel.repo_root.clone())
                        .map(|((path, line), repo)| (repo.join(path), line));
                    list = list.child(
                        gpui::div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .when(wrap, |style| style.items_start())
                            .gap_1()
                            .px_1()
                            .bg(gpui::rgba(if in_sel {
                                (theme.blue << 8) | 0x40
                            } else if line.tag == nn_git::DiffTag::Equal {
                                (theme.surface << 8) | 0xff
                            } else {
                                bg
                            }))
                            .text_size(px(11.))
                            .child(
                                gpui::div()
                                    .w(px(34.))
                                    .text_align(gpui::TextAlign::Right)
                                    .text_color(rgb(secondary_text(theme)))
                                    .text_size(px(10.))
                                    .child(
                                        line.old_line.map(|n| n.to_string()).unwrap_or_default(),
                                    ),
                            )
                            .child(
                                gpui::div()
                                    .w(px(34.))
                                    .text_align(gpui::TextAlign::Right)
                                    .text_color(rgb(secondary_text(theme)))
                                    .text_size(px(10.))
                                    .child(
                                        line.new_line.map(|n| n.to_string()).unwrap_or_default(),
                                    ),
                            )
                            .child(gpui::div().w(px(10.)).text_color(rgb(fg)).child(sign))
                            .child({
                                let text = gpui::div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_color(rgb(fg))
                                    .child(line.text.clone());
                                if wrap {
                                    text.whitespace_normal()
                                } else {
                                    text.whitespace_nowrap().overflow_hidden().text_ellipsis()
                                }
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |root, event: &MouseDownEvent, window, cx| {
                                    if event.modifiers.alt
                                        && let Some((path, line)) = jump.clone()
                                    {
                                        cx.stop_propagation();
                                        root.open_path_at_line(path, line, window, cx);
                                        return;
                                    }
                                    let shift = event.modifiers.shift;
                                    let cur = root.git_panel.selected_lines;
                                    let next = match (shift, cur) {
                                        (true, Some((sf, sh, _, _)))
                                            if sf == file_index && sh == hunk_index =>
                                        {
                                            Some((
                                                file_index,
                                                hunk_index,
                                                cur.unwrap().2.min(line_index),
                                                cur.unwrap().3.max(line_index),
                                            ))
                                        }
                                        _ => Some((file_index, hunk_index, line_index, line_index)),
                                    };
                                    root.git_panel.selected_lines = next;
                                    cx.notify();
                                }),
                            ),
                    );
                }
            }
        }
    }

    list.into_any_element()
}

/// 底部：最近操作提示 + 仓库路径。
/// 统一空态：居中图标 + 主句 + 引导句。
fn empty_state(
    theme: nn_ui::Theme,
    glyph: &'static str,
    glyph_color: u32,
    title: &'static str,
    hint: &'static str,
) -> gpui::Div {
    gpui::div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .py(px(28.))
        .px_4()
        .gap_1()
        .min_w(px(0.))
        .child(
            gpui::div()
                .text_size(px(20.))
                .text_color(rgb(glyph_color))
                .child(glyph),
        )
        .child(
            gpui::div()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(theme.fg))
                .child(title),
        )
        .child(
            gpui::div()
                .text_size(px(10.))
                .text_color(rgb(secondary_text(theme)))
                .child(hint),
        )
}

fn render_footer(root: &Root) -> gpui::Div {
    let theme = root.theme;
    let footer = root.git_panel.footer.clone();
    let (footer_text, footer_color) = match root.git_panel.footer_kind {
        FooterKind::Ok => (
            footer.map(|t| format!("✓ {t}")).unwrap_or_default(),
            theme.green,
        ),
        FooterKind::Err => (
            footer.map(|t| format!("⚠ {t}")).unwrap_or_default(),
            theme.red,
        ),
        FooterKind::Info => (footer.unwrap_or_default(), secondary_text(theme)),
    };
    let repo = root
        .git_panel
        .repo_root
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    gpui::div()
        .h(px(24.))
        .px_2()
        .flex()
        .items_center()
        .gap_2()
        .border_t_1()
        .border_color(rgb(theme.overlay))
        .child(
            gpui::div()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(11.))
                .text_color(rgb(footer_color))
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .child(footer_text),
        )
        .children({
            // 更改视图右下角显示三态计数（吸收原底部图例），其它视图显示仓库路径。
            let counts = if root.git_panel.view == GitView::Changes && root.git_panel.diff.is_none()
            {
                root.git_panel.status.as_ref().map(|s| {
                    format!(
                        "已暂存 {} · 更改 {} · 未跟踪 {}",
                        s.staged_count(),
                        s.unstaged_count(),
                        s.untracked_count()
                    )
                })
            } else if !repo.is_empty() {
                Some(repo)
            } else {
                None
            };
            counts.map(|t| {
                gpui::div()
                    .flex_none()
                    .text_size(px(10.))
                    .text_color(rgb(secondary_text(theme)))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(t)
            })
        })
}

/// 丢弃改动确认弹窗（破坏性操作前；模态遮罩）。
pub(super) fn render_confirm(root: &mut Root, cx: &mut gpui::Context<Root>) -> Option<AnyElement> {
    let confirm = root.git_confirm.as_ref()?;
    let theme = root.theme;
    // 按用途取标题 / 说明 / 确认按钮文案与动作。
    let (title, message, confirm_label) = match &confirm.kind {
        GitConfirmKind::Discard(paths) => (
            "丢弃工作区改动？".to_string(),
            format!(
                "以下文件的未暂存改动将被永久删除，无法通过 Git 恢复：\n{}",
                paths.join("\n")
            ),
            "丢弃".to_string(),
        ),
        GitConfirmKind::StashDrop(selector) => (
            format!("删除 {selector}？"),
            "删除后该 stash 无法恢复；如需保留请先恢复。".to_string(),
            "删除".to_string(),
        ),
        GitConfirmKind::BranchSwitch(name) => (
            format!("切换到 {name}？"),
            "当前工作区有未暂存改动，切换分支会带上这些改动继续。".to_string(),
            "切换".to_string(),
        ),
        GitConfirmKind::BranchDelete(name) => (
            format!("删除分支 {name}？"),
            "删除后该分支引用即消失；已合并的提交仍可通过其他分支或 reflog 找到。".to_string(),
            "删除".to_string(),
        ),
        GitConfirmKind::TagDelete(name) => (
            format!("删除标签 {name}？"),
            "删除后该标签引用即消失，不影响任何提交内容。".to_string(),
            "删除".to_string(),
        ),
        GitConfirmKind::CherryPick(hash) => (
            format!("拣选提交 {}？", short_hash(hash)),
            "将把该提交的改动应用到当前分支并创建新提交；如遇冲突需手动解决。".to_string(),
            "拣选".to_string(),
        ),
        GitConfirmKind::Revert(hash) => (
            format!("还原提交 {}？", short_hash(hash)),
            "将创建一个反向提交来撤销该提交的改动；如遇冲突需手动解决。".to_string(),
            "还原".to_string(),
        ),
        GitConfirmKind::DeleteUntracked(paths) => (
            "删除未跟踪文件？".to_string(),
            format!(
                "以下未跟踪文件 / 目录将被永久删除（不进入系统回收站）：\n{}",
                paths.join("\n")
            ),
            "删除".to_string(),
        ),
    };
    // 拣选用强调蓝，其余（丢弃/删除/还原等破坏性）用红。
    let confirm_bg = if matches!(confirm.kind, GitConfirmKind::CherryPick(_)) {
        theme.blue
    } else {
        theme.red
    };
    let card = gpui::div()
        .w(px(420.))
        .p_4()
        .rounded(px(nn_ui::theme::RADIUS_CARD))
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.overlay))
        .shadow_lg()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            gpui::div()
                .text_size(px(14.))
                .text_color(rgb(theme.fg))
                .child(title),
        )
        .child(
            gpui::div()
                .text_size(px(12.))
                .text_color(rgb(secondary_text(theme)))
                .child(message),
        )
        .child(
            gpui::div()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    gpui::div()
                        .id("git-confirm-cancel")
                        .px_3()
                        .py_1()
                        .rounded(px(4.))
                        .border_1()
                        .border_color(rgb(theme.overlay))
                        .text_size(px(12.))
                        .text_color(rgb(theme.fg))
                        .cursor(CursorStyle::PointingHand)
                        .child("取消")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                                root.git_confirm = None;
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    gpui::div()
                        .id("git-confirm-discard")
                        .px_3()
                        .py_1()
                        .rounded(px(4.))
                        .bg(rgb(confirm_bg))
                        .text_size(px(12.))
                        .text_color(rgb(theme.bg))
                        .cursor(CursorStyle::PointingHand)
                        .child(confirm_label)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                                let Some(confirm) = root.git_confirm.take() else {
                                    return;
                                };
                                match confirm.kind {
                                    GitConfirmKind::Discard(paths) => {
                                        run_action(root, GitAction::Discard(paths), cx);
                                    }
                                    GitConfirmKind::StashDrop(selector) => {
                                        run_action(root, GitAction::StashDrop(selector), cx);
                                    }
                                    GitConfirmKind::BranchSwitch(name) => {
                                        run_action(root, GitAction::SwitchBranch(name), cx);
                                    }
                                    GitConfirmKind::BranchDelete(name) => {
                                        run_action(root, GitAction::DeleteBranch(name), cx);
                                    }
                                    GitConfirmKind::TagDelete(name) => {
                                        run_action(root, GitAction::DeleteTag(name), cx);
                                    }
                                    GitConfirmKind::CherryPick(hash) => {
                                        run_action(root, GitAction::CherryPick(hash), cx);
                                    }
                                    GitConfirmKind::Revert(hash) => {
                                        run_action(root, GitAction::Revert(hash), cx);
                                    }
                                    GitConfirmKind::DeleteUntracked(paths) => {
                                        run_action(root, GitAction::DeleteUntracked(paths), cx);
                                    }
                                }
                            }),
                        ),
                ),
        );
    Some(
        gpui::div()
            .id("git-confirm-overlay")
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .key_context("GitConfirm")
            .track_focus(&root.modal_focus)
            .bg(gpui::rgba(theme.modal_backdrop))
            .child(card.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _: &MouseDownEvent, window, cx| {
                    root.git_confirm = None;
                    root.focus_active(window, cx);
                    cx.notify();
                }),
            )
            .into_any_element(),
    )
}

/// 文本输入提示弹窗：重命名分支 / 新建标签。
pub(super) fn render_prompt(root: &mut Root, cx: &mut gpui::Context<Root>) -> Option<AnyElement> {
    let prompt = root.git_prompt.as_ref()?;
    let theme = root.theme;
    let kind = prompt.kind.clone();
    let input = prompt.input.clone();
    let title = match &kind {
        GitPromptKind::RenameBranch(old) => format!("重命名分支 {old}"),
        GitPromptKind::CreateTag => "新建标签".to_string(),
        GitPromptKind::CreateTagAnnotated => "新建注释标签".to_string(),
        GitPromptKind::CreateBranchAt(hash) => format!("从此提交建分支（{hash}）"),
    };
    let input_for_ok = input.clone();
    let kind_for_ok = kind.clone();
    let card = gpui::div()
        .w(px(420.))
        .p_4()
        .rounded(px(nn_ui::theme::RADIUS_CARD))
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.overlay))
        .shadow_lg()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            gpui::div()
                .text_size(px(14.))
                .text_color(rgb(theme.fg))
                .child(title),
        )
        .child(gpui::div().px_1().child(input))
        .child(
            gpui::div()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    gpui::div()
                        .id("git-prompt-cancel")
                        .px_3()
                        .py_1()
                        .rounded(px(4.))
                        .border_1()
                        .border_color(rgb(theme.overlay))
                        .text_size(px(12.))
                        .text_color(rgb(theme.fg))
                        .cursor(CursorStyle::PointingHand)
                        .child("取消")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|root, _, window, cx| {
                                root.git_prompt = None;
                                root.focus_active(window, cx);
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    gpui::div()
                        .id("git-prompt-ok")
                        .px_3()
                        .py_1()
                        .rounded(px(4.))
                        .bg(rgb(theme.blue))
                        .text_size(px(12.))
                        .text_color(rgb(theme.bg))
                        .cursor(CursorStyle::PointingHand)
                        .child("确定")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |root, _, _window, cx| {
                                let name = input_for_ok.read(cx).content().trim().to_string();
                                if name.is_empty() {
                                    return;
                                }
                                match kind_for_ok.clone() {
                                    GitPromptKind::RenameBranch(old) => {
                                        if name == old || !is_valid_branch_name(&name) {
                                            return;
                                        }
                                        root.git_prompt = None;
                                        run_action(root, GitAction::RenameBranch(old, name), cx);
                                    }
                                    GitPromptKind::CreateTag => {
                                        if !is_valid_branch_name(&name) {
                                            return;
                                        }
                                        root.git_prompt = None;
                                        run_action(root, GitAction::CreateTag(name), cx);
                                    }
                                    GitPromptKind::CreateTagAnnotated => {
                                        if !is_valid_branch_name(&name) {
                                            return;
                                        }
                                        let message = name.clone();
                                        root.git_prompt = None;
                                        run_action(
                                            root,
                                            GitAction::CreateTagAnnotated(name, message),
                                            cx,
                                        );
                                    }
                                    GitPromptKind::CreateBranchAt(hash) => {
                                        if !is_valid_branch_name(&name) {
                                            return;
                                        }
                                        root.git_prompt = None;
                                        run_action(
                                            root,
                                            GitAction::CreateBranchAt(name, hash.clone()),
                                            cx,
                                        );
                                    }
                                }
                            }),
                        ),
                ),
        );
    Some(
        gpui::div()
            .id("git-prompt-overlay")
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .key_context("GitPrompt")
            .track_focus(&root.modal_focus)
            .bg(gpui::rgba(theme.modal_backdrop))
            .child(card.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _, window, cx| {
                    root.git_prompt = None;
                    root.focus_active(window, cx);
                    cx.notify();
                }),
            )
            .into_any_element(),
    )
}

/// 关闭更改列表行的右键菜单。
fn close_git_row_menu(root: &mut Root, cx: &mut gpui::Context<Root>) {
    root.git_row_menu = None;
    cx.notify();
}

/// 打开更改列表行的右键菜单（坐标钳制到视口内）。
#[allow(clippy::too_many_arguments)]
pub(super) fn open_git_row_menu(
    root: &mut Root,
    position: Point<Pixels>,
    display: String,
    abs: PathBuf,
    staged: bool,
    untracked: bool,
    index: usize,
    window: &mut Window,
    cx: &mut gpui::Context<Root>,
) {
    let viewport = window.viewport_size();
    let x = f32::from(position.x)
        .min(f32::from(viewport.width) - 210.)
        .max(4.);
    let y = f32::from(position.y)
        .min(f32::from(viewport.height) - 240.)
        .max(4.);
    root.git_row_menu = Some(GitRowMenuState {
        position: Point { x: px(x), y: px(y) },
        display,
        abs,
        staged,
        untracked,
        index,
    });
    cx.notify();
}

fn row_menu_entry(
    theme: nn_ui::Theme,
    id: &'static str,
    label: impl Into<gpui::SharedString>,
    danger: bool,
    cx: &mut gpui::Context<Root>,
    handler: impl Fn(&mut Root, &mut Window, &mut gpui::Context<Root>) + 'static,
) -> gpui::Stateful<gpui::Div> {
    gpui::div()
        .id(id)
        .flex()
        .items_center()
        .h(px(26.))
        .px_2()
        .rounded(px(3.))
        .text_size(px(12.))
        .text_color(rgb(if danger { theme.red } else { theme.fg }))
        .cursor(CursorStyle::PointingHand)
        .hover(|style| style.bg(rgb(theme.body_bg)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                handler(root, window, cx);
            }),
        )
        .child(label.into())
}

/// 更改列表行右键菜单。
pub(super) fn render_row_menu(root: &mut Root, cx: &mut gpui::Context<Root>) -> Option<AnyElement> {
    let menu = root.git_row_menu.as_ref()?;
    let theme = root.theme;
    let position = menu.position;
    let hist_path = menu.display.clone();

    // 若被右键的行在当前选中集合内，则对整批选中文件操作；否则只操作该行。
    let targets: Vec<(String, PathBuf, bool, bool)> =
        if root.git_panel.selected.contains(&menu.index) {
            selected_files(root, cx)
                .into_iter()
                .filter_map(|(_, row)| match row {
                    GitRow::File {
                        abs,
                        display,
                        staged,
                        untracked,
                        ..
                    } => Some((display, abs, staged, untracked)),
                    _ => None,
                })
                .collect()
        } else {
            vec![(
                menu.display.clone(),
                menu.abs.clone(),
                menu.staged,
                menu.untracked,
            )]
        };
    let count = targets.len();
    let any_untracked = targets.iter().any(|(_, _, _, untracked)| *untracked);
    let all_staged = !targets.is_empty() && targets.iter().all(|(_, _, staged, _)| *staged);
    let label_stage = if count > 1 {
        format!("暂存 {count} 个文件")
    } else {
        "暂存".to_string()
    };
    let label_unstage = if count > 1 {
        format!("取消暂存 {count} 个文件")
    } else {
        "取消暂存".to_string()
    };
    let label_discard = if count > 1 {
        format!("丢弃 {count} 个文件改动")
    } else {
        "丢弃改动".to_string()
    };

    let mut card = gpui::div()
        .absolute()
        .left(position.x)
        .top(position.y)
        .w(px(200.))
        .p_1()
        .rounded(px(6.))
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.overlay))
        .shadow_lg()
        .flex()
        .flex_col()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
        );

    if all_staged {
        let paths: Vec<String> = targets.iter().map(|(d, _, _, _)| d.clone()).collect();
        card = card.child(row_menu_entry(
            theme,
            "grm-unstage",
            label_unstage.clone(),
            false,
            cx,
            move |root, _, cx| {
                close_git_row_menu(root, cx);
                run_action(root, GitAction::Unstage(paths.clone()), cx);
            },
        ));
    } else {
        let paths: Vec<String> = targets.iter().map(|(d, _, _, _)| d.clone()).collect();
        card = card.child(row_menu_entry(
            theme,
            "grm-stage",
            label_stage.clone(),
            false,
            cx,
            move |root, _, cx| {
                close_git_row_menu(root, cx);
                run_action(root, GitAction::Stage(paths.clone()), cx);
            },
        ));
        if !any_untracked {
            let paths: Vec<String> = targets.iter().map(|(d, _, _, _)| d.clone()).collect();
            card = card.child(row_menu_entry(
                theme,
                "grm-discard",
                label_discard.clone(),
                true,
                cx,
                move |root, window, cx| {
                    close_git_row_menu(root, cx);
                    root.git_confirm = Some(GitConfirmState {
                        kind: GitConfirmKind::Discard(paths.clone()),
                    });
                    window.focus(&root.modal_focus);
                    cx.notify();
                },
            ));
        }
    }

    if any_untracked {
        let unt_paths: Vec<String> = targets
            .iter()
            .filter(|(_, _, _, untracked)| *untracked)
            .map(|(display, _, _, _)| display.clone())
            .collect();
        let label_delete = if unt_paths.len() > 1 {
            format!("删除 {} 个未跟踪文件", unt_paths.len())
        } else {
            "删除未跟踪文件".to_string()
        };
        card = card.child(row_menu_entry(
            theme,
            "grm-delete-untracked",
            label_delete,
            true,
            cx,
            move |root, window, cx| {
                close_git_row_menu(root, cx);
                root.git_confirm = Some(GitConfirmState {
                    kind: GitConfirmKind::DeleteUntracked(unt_paths.clone()),
                });
                window.focus(&root.modal_focus);
                cx.notify();
            },
        ));
    }

    card = card.child(row_menu_entry(
        theme,
        "grm-file-history",
        "查看文件历史",
        false,
        cx,
        move |root, _, cx| {
            close_git_row_menu(root, cx);
            root.git_panel.history_path = Some(hist_path.clone());
            root.git_panel.view = GitView::History;
            root.git_panel.log.clear();
            root.git_panel.log_limit = 50;
            fetch_log(root, cx);
        },
    ));

    let paths: Vec<String> = targets.iter().map(|(d, _, _, _)| d.clone()).collect();
    card = card.child(row_menu_entry(
        theme,
        "grm-ignore",
        "加入 .gitignore",
        false,
        cx,
        move |root, _, cx| {
            close_git_row_menu(root, cx);
            run_action(root, GitAction::AddToGitignore(paths.clone()), cx);
        },
    ));

    card = card.child(gpui::div().h(px(1.)).my_1().mx_1().bg(rgb(theme.overlay)));

    // 在编辑器打开：只对被右键的行（未跟踪文件时用显示路径）。
    let abs_open = menu.abs.clone();
    card = card.child(row_menu_entry(
        theme,
        "grm-open",
        "在编辑器打开",
        false,
        cx,
        move |root, _, cx| {
            close_git_row_menu(root, cx);
            let _ = root.open_path(abs_open.clone(), cx);
        },
    ));

    let copy_paths: Vec<String> = targets.iter().map(|(d, _, _, _)| d.clone()).collect();
    card = card.child(row_menu_entry(
        theme,
        "grm-copy",
        if count > 1 {
            "复制路径（每行一个）"
        } else {
            "复制路径"
        },
        false,
        cx,
        move |root, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copy_paths.join("\n")));
            root.git_panel.footer = Some(if count > 1 {
                format!("已复制 {} 条路径", count)
            } else {
                "已复制路径".into()
            });
            close_git_row_menu(root, cx);
        },
    ));

    Some(
        gpui::div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _: &MouseDownEvent, _, cx| close_git_row_menu(root, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|root, _: &MouseDownEvent, _, cx| close_git_row_menu(root, cx)),
            )
            .child(card)
            .into_any_element(),
    )
}

/// 关闭历史提交行的右键菜单。
fn close_git_commit_menu(root: &mut Root, cx: &mut gpui::Context<Root>) {
    root.git_commit_menu = None;
    cx.notify();
}

/// 打开历史提交行的右键菜单（坐标钳制到视口内；按 id 定位，滚动后仍指向同一提交）。
pub(super) fn open_commit_menu(
    root: &mut Root,
    position: Point<Pixels>,
    id: String,
    subject: String,
    window: &mut Window,
    cx: &mut gpui::Context<Root>,
) {
    let viewport = window.viewport_size();
    let x = f32::from(position.x)
        .min(f32::from(viewport.width) - 220.)
        .max(4.);
    let y = f32::from(position.y)
        .min(f32::from(viewport.height) - 260.)
        .max(4.);
    root.git_commit_menu = Some(GitCommitMenuState {
        position: Point { x: px(x), y: px(y) },
        id,
        subject,
    });
    cx.notify();
}

/// 历史提交行右键菜单：复制 / 查看改动 / 拣选 / 还原 / 建分支。
pub(super) fn render_commit_menu(
    root: &mut Root,
    cx: &mut gpui::Context<Root>,
) -> Option<AnyElement> {
    let menu = root.git_commit_menu.as_ref()?;
    let theme = root.theme;
    let position = menu.position;
    let id = menu.id.clone();
    let subject = menu.subject.clone();

    let mut card = gpui::div()
        .absolute()
        .left(position.x)
        .top(position.y)
        .w(px(210.))
        .p_1()
        .rounded(px(6.))
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.overlay))
        .shadow_lg()
        .flex()
        .flex_col()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
        );

    // 复制完整哈希。
    let id_copy = id.clone();
    card = card.child(row_menu_entry(
        theme,
        "gcm-copy-hash",
        "复制哈希",
        false,
        cx,
        move |root, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(id_copy.clone()));
            root.git_panel.footer = Some("已复制完整哈希".into());
            close_git_commit_menu(root, cx);
        },
    ));

    // 复制提交主题。
    let subject_copy = subject.clone();
    card = card.child(row_menu_entry(
        theme,
        "gcm-copy-subject",
        "复制提交主题",
        false,
        cx,
        move |root, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(subject_copy.clone()));
            root.git_panel.footer = Some("已复制提交主题".into());
            close_git_commit_menu(root, cx);
        },
    ));

    // 查看改动文件（进入提交详情：文件列表 + 只读 diff 标签）。
    let id_detail = id.clone();
    card = card.child(row_menu_entry(
        theme,
        "gcm-detail",
        "查看改动文件",
        false,
        cx,
        move |root, _, cx| {
            close_git_commit_menu(root, cx);
            if let Some(entry) = root
                .git_panel
                .log
                .iter()
                .find(|e| e.id == id_detail)
                .cloned()
            {
                open_commit_detail(root, entry, cx);
            }
        },
    ));

    card = card.child(gpui::div().h(px(1.)).my_1().mx_1().bg(rgb(theme.overlay)));

    // 拣选此提交（确认后执行）。
    let id_cherry = id.clone();
    card = card.child(row_menu_entry(
        theme,
        "gcm-cherry-pick",
        "拣选此提交…",
        false,
        cx,
        move |root, window, cx| {
            close_git_commit_menu(root, cx);
            root.git_confirm = Some(GitConfirmState {
                kind: GitConfirmKind::CherryPick(id_cherry.clone()),
            });
            window.focus(&root.modal_focus);
            cx.notify();
        },
    ));

    // 还原此提交（确认后执行）。
    let id_revert = id.clone();
    card = card.child(row_menu_entry(
        theme,
        "gcm-revert",
        "还原此提交…",
        true,
        cx,
        move |root, window, cx| {
            close_git_commit_menu(root, cx);
            root.git_confirm = Some(GitConfirmState {
                kind: GitConfirmKind::Revert(id_revert.clone()),
            });
            window.focus(&root.modal_focus);
            cx.notify();
        },
    ));

    // 从此提交新建分支。
    let id_branch = id.clone();
    card = card.child(row_menu_entry(
        theme,
        "gcm-branch",
        "从此提交新建分支…",
        false,
        cx,
        move |root, window, cx| {
            close_git_commit_menu(root, cx);
            open_create_branch_at_prompt(root, id_branch.clone(), window, cx);
        },
    ));

    Some(
        gpui::div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _: &MouseDownEvent, _, cx| close_git_commit_menu(root, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|root, _: &MouseDownEvent, _, cx| close_git_commit_menu(root, cx)),
            )
            .child(card)
            .into_any_element(),
    )
}

/// 关闭贮藏行菜单。
fn close_stash_menu(root: &mut Root, cx: &mut gpui::Context<Root>) {
    root.git_stash_menu = None;
    cx.notify();
}

/// 打开贮藏行菜单（坐标钳制到视口内）。
pub(super) fn open_stash_menu(
    root: &mut Root,
    position: Point<Pixels>,
    selector: String,
    window: &mut Window,
    cx: &mut gpui::Context<Root>,
) {
    let viewport = window.viewport_size();
    let x = f32::from(position.x)
        .min(f32::from(viewport.width) - 190.)
        .max(4.);
    let y = f32::from(position.y)
        .min(f32::from(viewport.height) - 160.)
        .max(4.);
    root.git_stash_menu = Some(GitStashMenuState {
        position: Point { x: px(x), y: px(y) },
        selector,
    });
    cx.notify();
}

/// 贮藏行「⋯」菜单：预览 / 恢复 / 删除。
pub(super) fn render_stash_menu(
    root: &mut Root,
    cx: &mut gpui::Context<Root>,
) -> Option<AnyElement> {
    let menu = root.git_stash_menu.as_ref()?;
    let theme = root.theme;
    let position = menu.position;
    let selector = menu.selector.clone();

    let mut card = gpui::div()
        .absolute()
        .left(position.x)
        .top(position.y)
        .w(px(180.))
        .p_1()
        .rounded(px(6.))
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.overlay))
        .shadow_lg()
        .flex()
        .flex_col()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
        );

    let sel_preview = selector.clone();
    card = card.child(row_menu_entry(
        theme,
        "gsm-preview",
        "预览",
        false,
        cx,
        move |root, _, cx| {
            close_stash_menu(root, cx);
            open_stash_preview(root, sel_preview.clone(), cx);
        },
    ));

    let sel_pop = selector.clone();
    card = card.child(row_menu_entry(
        theme,
        "gsm-pop",
        "恢复（应用并删除）",
        false,
        cx,
        move |root, _, cx| {
            close_stash_menu(root, cx);
            run_action(root, GitAction::StashPop(sel_pop.clone()), cx);
        },
    ));

    let sel_drop = selector.clone();
    card = card.child(row_menu_entry(
        theme,
        "gsm-drop",
        "删除…",
        true,
        cx,
        move |root, window, cx| {
            close_stash_menu(root, cx);
            root.git_confirm = Some(GitConfirmState {
                kind: GitConfirmKind::StashDrop(sel_drop.clone()),
            });
            window.focus(&root.modal_focus);
            cx.notify();
        },
    ));

    Some(
        gpui::div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _: &MouseDownEvent, _, cx| close_stash_menu(root, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|root, _: &MouseDownEvent, _, cx| close_stash_menu(root, cx)),
            )
            .child(card)
            .into_any_element(),
    )
}

/// ISO8601 → 本地时间标签：今天 / 昨天 / MM-DD。
fn day_label(iso: &str) -> String {
    use chrono::{DateTime, Local, NaiveDate};
    let Ok(dt) = DateTime::parse_from_rfc3339(iso) else {
        return iso.get(..10).unwrap_or("").to_string();
    };
    let date: NaiveDate = dt.with_timezone(&Local).date_naive();
    let today = Local::now().date_naive();
    if date == today {
        "今天".into()
    } else if date + chrono::Duration::days(1) == today {
        "昨天".into()
    } else {
        date.format("%Y-%m-%d").to_string()
    }
}

/// 把单个 DiffFile 渲染成 unified 文本（复制用）。
fn render_diff_text(file: &DiffFile) -> String {
    let mut out = format!(
        "diff --git a/{} b/{}",
        file.path.display(),
        file.path.display()
    );
    for hunk in &file.hunks {
        out.push_str(&format!(
            "\n@@ -{},{} +{},{} @@\n",
            hunk.old_start,
            hunk.lines.iter().filter(|l| l.old_line.is_some()).count(),
            hunk.new_start,
            hunk.lines.iter().filter(|l| l.new_line.is_some()).count()
        ));
        for line in &hunk.lines {
            let sign = match line.tag {
                nn_git::DiffTag::Insert => "+",
                nn_git::DiffTag::Delete => "-",
                nn_git::DiffTag::Binary => "·",
                nn_git::DiffTag::Equal => " ",
            };
            out.push_str(&format!("{}{}\n", sign, line.text));
        }
    }
    out
}

/// 展示用的 `day HH:MM`（今天 / 昨天 / MM-DD）。
fn format_datetime(iso: &str) -> String {
    use chrono::{DateTime, Local};
    let Ok(dt) = DateTime::parse_from_rfc3339(iso) else {
        let date = iso.get(..10).unwrap_or("");
        let time = iso.get(11..16).unwrap_or("00:00");
        return format!("{date} {time}");
    };
    let local = dt.with_timezone(&Local);
    format!("{} {}", day_label(iso), local.format("%H:%M"))
}

/// 解析 ref 装饰，剥掉 `HEAD -> ` / `tag: ` 前缀，返回（展示文本, 是否为 HEAD 分支, 是否为 tag）。
///
/// `%D` 的输出形如 `HEAD -> main, tag: v1.2.3, origin/main`；这里只负责把单个
/// ref 拆成「干净标签 + 语义标记」，颜色由调用方按标记决定。
fn ref_display(raw: &str) -> (&str, bool, bool) {
    let s = raw.trim();
    if let Some(rest) = s.strip_prefix("HEAD -> ") {
        (rest, true, false)
    } else if let Some(rest) = s.strip_prefix("tag: ") {
        (rest, false, true)
    } else if s == "HEAD" {
        ("HEAD", true, false)
    } else {
        (s, false, false)
    }
}

/// 紧凑时间标签：今天 → `HH:MM`，昨天 → `昨天`，更早 → `MM-DD`。
///
/// 与 [`format_datetime`] 的差别是去掉年份、并把「今天」的日期信息省掉，
/// 给窄栏元信息行省出宽度，让作者名不必被省略。
fn short_time(iso: &str) -> String {
    use chrono::{DateTime, Local};
    let Ok(dt) = DateTime::parse_from_rfc3339(iso) else {
        return iso.get(..10).unwrap_or("").to_string();
    };
    let local = dt.with_timezone(&Local);
    let date = local.date_naive();
    let today = Local::now().date_naive();
    if date == today {
        local.format("%H:%M").to_string()
    } else if date + chrono::Duration::days(1) == today {
        "昨天".into()
    } else {
        date.format("%m-%d").to_string()
    }
}

/// 提交哈希的前 7 位（确认弹窗 / 提示用；不足 7 位则原样返回）。
fn short_hash(hash: &str) -> &str {
    &hash[..hash.len().min(7)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use nn_git::{BranchStatus, FileEntry, MergeState, StatusKind};

    fn status(entries: Vec<FileEntry>) -> RepoStatus {
        RepoStatus {
            branch: BranchStatus {
                head: Some("main".into()),
                upstream: None,
                ahead: 1,
                behind: 2,
                detached: false,
                unborn: false,
            },
            entries,
            merge_state: MergeState::None,
            truncated: false,
        }
    }

    fn entry(path: &str, index: Option<StatusKind>, worktree: Option<StatusKind>) -> FileEntry {
        FileEntry {
            path: PathBuf::from(path),
            orig_path: None,
            index,
            worktree,
        }
    }

    #[test]
    fn groups_entries_into_three_sections() {
        let repo = Path::new("/repo");
        let s = status(vec![
            entry("a.rs", Some(StatusKind::Modified), None),
            entry("b.rs", None, Some(StatusKind::Modified)),
            entry("new.md", None, Some(StatusKind::Untracked)),
        ]);
        let rows = build_rows(&s, repo);
        assert_eq!(rows[0], GitRow::Group("已暂存 (1)".into()));
        assert_eq!(rows[2], GitRow::Group("更改 (1)".into()));
        assert_eq!(rows[4], GitRow::Group("未跟踪 (1)".into()));
        match &rows[1] {
            GitRow::File {
                letter,
                display,
                abs,
                ..
            } => {
                assert_eq!(*letter, 'M');
                assert_eq!(display, "a.rs");
                assert_eq!(abs, &PathBuf::from("/repo/a.rs"));
            }
            other => panic!("expected file row, got {other:?}"),
        }
    }

    #[test]
    fn conflicts_get_their_own_group_and_are_excluded_elsewhere() {
        let repo = Path::new("/repo");
        let s = status(vec![
            entry(
                "conflict.txt",
                Some(StatusKind::Unmerged),
                Some(StatusKind::Unmerged),
            ),
            entry("changed.txt", None, Some(StatusKind::Modified)),
        ]);
        assert!(s.has_conflicts());
        let rows = build_rows(&s, repo);
        assert_eq!(rows[0], GitRow::Group("冲突 (1)".into()));
        let files: Vec<_> = rows
            .iter()
            .filter_map(|row| match row {
                GitRow::File { display, .. } => Some(display.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(files, vec!["conflict.txt", "changed.txt"]);
        assert_eq!(files.iter().filter(|f| **f == "conflict.txt").count(), 1);
    }

    #[test]
    fn clean_status_has_no_rows() {
        assert!(build_rows(&status(vec![]), Path::new("/repo")).is_empty());
    }

    #[test]
    fn fake_client_snapshot_roundtrips() {
        use crate::git_client::FakeGitClient;

        let client = Arc::new(FakeGitClient {
            snapshot: Some(StatusSnapshot {
                repo_root: PathBuf::from("/repo"),
                status: status(vec![]),
            }),
            error: None,
        });
        let writer = Arc::new(FakeGitClient {
            snapshot: Some(StatusSnapshot {
                repo_root: PathBuf::from("/repo"),
                status: status(vec![]),
            }),
            error: None,
        });
        let browser = Arc::new(FakeGitClient {
            snapshot: None,
            error: None,
        });
        let panel = GitPanelState::with_client(client, writer, browser);
        let snapshot = panel.client.refresh(Path::new("/repo")).unwrap();
        assert_eq!(snapshot.repo_root, PathBuf::from("/repo"));
    }

    #[test]
    fn stale_generation_is_dropped() {
        let mut panel = GitPanelState::new();
        panel.generation = 5;
        let snapshot = StatusSnapshot {
            repo_root: PathBuf::from("/repo"),
            status: status(vec![]),
        };
        assert!(!panel.accept(4, Ok(snapshot.clone())), "旧代次应丢弃");
        assert!(panel.accept(5, Ok(snapshot)));
        assert!(panel.status.is_some());
    }

    #[test]
    fn error_clears_status_and_sets_message() {
        let mut panel = GitPanelState::new();
        panel.generation = 1;
        assert!(panel.accept(1, Err(nn_git::GitError::NotARepo)));
        assert!(panel.status.is_none());
        assert_eq!(panel.error.as_deref(), Some("所选目录不在 Git 仓库内"));
    }

    #[test]
    fn action_labels_and_path_counts() {
        assert_eq!(
            GitAction::Stage(vec!["a".into()]).ok_label(),
            "已暂存 1 个文件"
        );
        assert_eq!(
            GitAction::Unstage(vec!["a".into(), "b".into()]).ok_label(),
            "已取消暂存 2 个文件"
        );
        assert_eq!(
            GitAction::Discard(vec!["a".into()]).ok_label(),
            "已丢弃 1 个文件的改动"
        );
        assert_eq!(GitAction::Commit("msg".into()).ok_label(), "已提交");
    }

    #[test]
    fn numstat_merges_staged_and_unstaged() {
        let mut panel = GitPanelState::new();
        panel.apply_numstat(
            &[NumStat {
                path: PathBuf::from("a.rs"),
                added: Some(1),
                removed: Some(0),
            }],
            &[NumStat {
                path: PathBuf::from("a.rs"),
                added: Some(2),
                removed: Some(3),
            }],
        );
        assert_eq!(panel.numstat.get("a.rs"), Some(&(3, 3)));
    }

    #[test]
    fn numstat_handles_brace_abbreviated_rename() {
        assert_eq!(
            numstat_keys("src/{file.rs => other.rs}"),
            vec![
                "src/{file.rs => other.rs}".to_string(),
                "src/other.rs".to_string()
            ]
        );
        assert_eq!(
            numstat_keys("{a.rs => b.rs}"),
            vec!["{a.rs => b.rs}".to_string(), "b.rs".to_string()]
        );
    }

    #[test]
    fn numstat_rename_registers_new_path_alias() {
        assert_eq!(
            numstat_keys("old.rs => new.rs"),
            vec!["old.rs => new.rs".to_string(), "new.rs".to_string()]
        );
    }

    #[test]
    fn branch_label_shows_ahead_behind() {
        let branch = BranchStatus {
            head: Some("main".into()),
            upstream: Some("origin/main".into()),
            ahead: 2,
            behind: 1,
            detached: false,
            unborn: false,
        };
        assert_eq!(branch_label(&branch), "main ↑2 ↓1");
    }

    #[test]
    fn branch_name_validation() {
        assert!(super::is_valid_branch_name("feature/x"));
        assert!(super::is_valid_branch_name("v1.2.3"));
        assert!(!super::is_valid_branch_name("has space"));
        assert!(!super::is_valid_branch_name("a..b"));
        assert!(!super::is_valid_branch_name("~bad"));
        assert!(!super::is_valid_branch_name("-dash"));
        assert!(!super::is_valid_branch_name(""));
    }

    #[test]
    fn ref_display_strips_prefixes() {
        assert_eq!(super::ref_display("HEAD -> main"), ("main", true, false));
        assert_eq!(super::ref_display("tag: v1.2.3"), ("v1.2.3", false, true));
        assert_eq!(
            super::ref_display("origin/main"),
            ("origin/main", false, false)
        );
        assert_eq!(super::ref_display("HEAD"), ("HEAD", true, false));
        assert_eq!(super::ref_display("  main  "), ("main", false, false));
    }

    #[test]
    fn short_hash_takes_seven() {
        assert_eq!(super::short_hash("0123456789abcdef"), "0123456");
        assert_eq!(super::short_hash("abc"), "abc");
        assert_eq!(super::short_hash(""), "");
    }

    #[test]
    fn short_time_formats() {
        use chrono::Local;
        let now = Local::now();
        assert_eq!(
            super::short_time(&now.to_rfc3339()),
            now.format("%H:%M").to_string(),
            "今天应显示 HH:MM"
        );
        // 明显较早的日期：显示为 MM-DD（与该本地日期一致）。
        let iso = "2001-02-03T12:00:00+00:00";
        let local = chrono::DateTime::parse_from_rfc3339(iso)
            .unwrap()
            .with_timezone(&Local);
        assert_eq!(super::short_time(iso), local.format("%m-%d").to_string());
        // 无法解析：退回前 10 个字符。
        assert_eq!(super::short_time("not-a-date"), "not-a-date");
    }

    fn log_entry_at(id: &str, iso: &str) -> nn_git::LogEntry {
        nn_git::LogEntry {
            id: id.to_string(),
            short_id: id.chars().take(7).collect(),
            author_name: "张三".to_string(),
            author_email: String::new(),
            author_date_iso: iso.to_string(),
            subject: format!("提交 {id}"),
            refs: Vec::new(),
            added: 0,
            removed: 0,
        }
    }

    #[test]
    fn row_child_index_accounts_for_day_headers_and_filter() {
        // 三天两条：A,A,B → 子元素布局 [头A, 行0, 行1, 头B, 行2]。
        let entries = vec![
            log_entry_at("aaaaaaa1", "2000-01-01T10:00:00+00:00"),
            log_entry_at("aaaaaaa2", "2000-01-01T11:00:00+00:00"),
            log_entry_at("bbbbbbb3", "2000-01-02T10:00:00+00:00"),
        ];
        // 无过滤框（base 0）。
        assert_eq!(super::history_row_child_index(&entries, false, 0), Some(1));
        assert_eq!(super::history_row_child_index(&entries, false, 1), Some(2));
        assert_eq!(super::history_row_child_index(&entries, false, 2), Some(4));
        assert_eq!(super::history_row_child_index(&entries, false, 9), None);
        // 有过滤框时整体右移一位。
        assert_eq!(super::history_row_child_index(&entries, true, 0), Some(2));
        assert_eq!(super::history_row_child_index(&entries, true, 2), Some(5));
    }
}
