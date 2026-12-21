//! NextNote 主程序。
//!
//! 当前形态：单窗口 + 多标签（每个标签一个 `nn-ui::CodeEditor` 实体）。
//!
//! 分层原则（继承 nextmd 的 EditorEvent 协议）：UI 不落盘——编辑器只发
//! `Changed` / `Save` 事件，文件 IO、自动保存、崩溃恢复全部在本层。
//!
//! 保存链路（继承 nextmd storage.rs）：
//! * 显式保存 / 自动保存都走**原子写**（临时文件 → fsync → rename）
//! * 每个标签各自防抖自动保存（有路径的文件）；无路径文件只标脏，
//!   首次保存走平台「另存为」对话框
//! * 每次自动保存同步写**崩溃恢复快照**；保存成功后清除（仅清对应快照）
//! * 启动时若存在恢复快照且比原文件新 → 状态栏提示（M1 补恢复对话框）
//!
//! 标签：顺序 / 路径 / 活动索引由 `nextnote::tabs::TabSet` 管理（headless
//! 可测），本文件只负责实体生命周期、焦点与持久化编排。

mod about;
mod command_palette;
mod editor_menu;
mod encoding_picker;
mod fuzzy;
mod git_client;
mod git_panel;
mod global_search;
mod goto_line;
mod goto_symbol;
mod i18n;
mod keyrefs;
mod language_picker;
mod logging;
mod menu_bar;
mod outline;
mod quick_open;
mod selftest;
mod settings_ui;
mod sidebar;
mod single_instance;
mod snippets;
mod tab_menu;
mod toolbox;
mod watcher;

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, AppContext, Application, Bounds, Context, CursorStyle, DragMoveEvent,
    Entity, FocusHandle, KeyBinding, MouseButton, MouseDownEvent, PathPromptOptions, Pixels, Task,
    TitlebarOptions, Window, WindowBounds, WindowOptions, actions, prelude::*, px, rgb, size,
};
use nextnote::settings::Settings;
use nextnote::storage::{self, FileStamp, RecoveryDoc, SessionState};
use nextnote::tabs::TabSet;
use nn_core::{
    EncodingId, LineEnding, PLAIN, TextDocument, decode, detect_indentation, detect_language,
    detect_line_ending, is_binary, is_binary_extension, normalize_to_lf,
};
use nn_ui::{CodeEditor, DocumentMeta, EditorEvent, EditorPrefs, Theme};

actions!(
    tabs,
    [
        NewTab,
        OpenTab,
        CloseTab,
        ReopenClosedTab,
        NextTab,
        PrevTab,
        SaveAs,
        ToggleSettings,
        SaveActive,
        SaveAll,
        QuitApp,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        ToggleWordWrap,
        ToggleFullscreen,
        ToggleZen,
        OpenMenuFile,
        OpenMenuEdit,
        OpenMenuText,
        OpenMenuView,
        OpenMenuHelp,
        NavBack,
        NavForward,
        CommandPalette,
        CommandPaletteAccept,
        CommandPaletteCancel,
        GotoSymbol,
        GotoSymbolAccept,
        GotoSymbolCancel,
        QuickOpen,
        QuickOpenAccept,
        QuickOpenCancel,
        ToggleSidebar,
        FocusSidebar,
        ToggleGitPanel,
        GitConfirmDiscard,
        GitConfirmCancel,
        GitHistoryUp,
        GitHistoryDown,
        GitHistoryRangeUp,
        GitHistoryRangeDown,
        GitHistoryOpen,
        GitHistoryCancel,
        GitToggleStage,
        GitDiscardSelected,
        GitCommit,
        SidebarUp,
        SidebarDown,
        SidebarLeft,
        SidebarRight,
        SidebarActivate,
        SidebarEscape,
        SidebarPromptAccept,
        SidebarPromptCancel,
        GoToLine,
        GoToLineAccept,
        GoToLineCancel,
        EditorMenuCancel,
        GlobalSearch,
        GlobalSearchAccept,
        GlobalSearchCancel,
        ToggleToolbox,
        ToolboxRun,
        ToggleSplit,
        ToggleSplitVertical,
        SwapPanes,
        FocusMainPane,
        FocusSplitPane,
        ToggleOutline
    ]
);

/// 一个已打开文档的内存表示（读盘结果）。
struct LoadedFile {
    doc: TextDocument,
    meta: DocumentMeta,
    warning: Option<String>,
}

/// 单个标签：编辑器实体 + 自己的防抖自动保存任务。
struct Tab {
    /// 稳定 id：事件订阅闭包里用它找回标签（索引会因关闭而移动）。
    id: u64,
    editor: Entity<CodeEditor>,
    autosave_task: Option<Task<()>>,
    /// 上次从磁盘加载 / 写盘时的文件戳，用于外部修改检测。
    stamp: Option<FileStamp>,
    /// 非文件标签（如只读 diff）的展示名。
    title: Option<String>,
}

/// 外部修改引发的冲突（本地有未保存改动，不能直接重载）。
struct FileConflict {
    tab_id: u64,
    path: PathBuf,
    /// 文件被外部删除（而非内容变化）；面板提示与处理按钮不同。
    deleted: bool,
}

/// 冲突处理方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConflictAction {
    Reload,
    KeepLocal,
    /// 文件被外部删除：把标签内容重新写回磁盘。
    Recreate,
    /// 文件被外部删除：关闭该标签。
    Drop,
}

/// 等待「另存为」结果的标签。
struct PendingSaveAs {
    tab_id: u64,
    /// 另存为成功后是否关闭该标签（关闭脏的未命名标签时）。
    close_after: bool,
}

#[derive(Clone, Copy)]
enum ToastKind {
    Success,
    Error,
}

/// 右下角轻提示（3 秒后自动消失）。
struct ToastEntry {
    id: u64,
    text: String,
    kind: ToastKind,
}

/// 导航历史的一条记录（标签 + 光标字节偏移）。
#[derive(Clone, Copy)]
struct NavPos {
    tab_id: u64,
    offset: usize,
}

/// 侧栏分区：文件树 / 大纲。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SidebarPane {
    Files,
    Outline,
    Git,
}

/// 分屏方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SplitAxis {
    /// 左右分屏（分隔条竖直）。
    Horizontal,
    /// 上下分屏（分隔条水平）。
    Vertical,
}

/// 分屏：副 pane 显示哪个标签 + 谁持有焦点。
///
/// 采用「单 TabSet + 双 pane」方案：主 pane 用 `TabSet` 的 active 索引，
/// 副 pane 只记录一个标签 id。这样同一文件不会开两份（撤销栈 / 外部修改
/// 检测都只有一条链路），关闭 pane 时只需清空 id。
#[derive(Debug, Clone, Copy, PartialEq)]
struct SplitPane {
    /// 副 pane 显示的标签 id（`Tab.id`，稳定不随索引移动）。
    tab_id: u64,
    /// 分隔条位置占可用尺寸的比例（0.2–0.8）。
    ratio: f32,
    /// 分屏方向（左右 / 上下）。
    axis: SplitAxis,
}

/// 焦点所在的 pane。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pane {
    Main,
    Split,
}

/// 分屏分隔条拖拽载荷（只做类型标记，位置从鼠标事件取）。
#[derive(Clone, Copy, Debug)]
struct SplitDividerDrag;

/// 标签拖拽（排序）载荷：记录被拖标签的索引。
#[derive(Clone, Copy, Debug)]
struct TabDrag(#[allow(dead_code)] usize);

/// 标签拖拽预览（0 尺寸，不遮挡）。
struct TabDragGhost;

impl gpui::Render for TabDragGhost {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        gpui::div().size(px(0.))
    }
}

/// 窗口根视图：标签集合 + 应用级编排（自动保存任务 / 会话 / 对话框）。
struct Root {
    tabs: TabSet<Tab>,
    next_id: u64,
    /// 运行时设置（设置窗口 M1 接入；当前只有编辑器偏好被取用）。
    #[allow(dead_code)]
    settings: Settings,
    prefs: EditorPrefs,
    theme: Theme,
    /// 监听窗口外观（系统亮/暗）变化的订阅；持有它才不会被 Drop 取消。
    /// 「跟随系统」模式下运行中切系统主题需要靠它实时重算。
    appearance_sub: Option<gpui::Subscription>,
    show_line_numbers: bool,
    /// 自动保存防抖；`None` = 关闭自动保存（仍写崩溃恢复快照）
    autosave_delay: Option<Duration>,
    /// 窗口句柄：异步回调（保存 / 打开对话框）里重新聚焦活动标签用。
    window: Option<AnyWindowHandle>,
    /// 正在等待结果的另存为；同一时间只允许一个对话框。
    save_as: Option<PendingSaveAs>,
    /// 打开文件对话框是否在等待结果（防重复弹窗）。
    open_dialog_active: bool,
    /// 启动时发现的恢复快照（有值时显示「恢复 / 丢弃」模态框）。
    recovery: Option<RecoveryPrompt>,
    /// 模态框焦点：弹窗期间把键盘从编辑器上拿走。
    modal_focus: FocusHandle,
    /// 文件树侧栏的键盘焦点（方向键导航 / `Ctrl+Shift+E`）。
    sidebar_focus: FocusHandle,
    /// Git 面板的键盘焦点（更改列表导航 / 暂存 / 丢弃）。
    git_panel_focus: FocusHandle,
    /// Git 列表焦点（键盘导航只在列表上生效，避免拦截过滤框空格）。
    git_list_focus: FocusHandle,
    /// 设置面板是否打开。
    settings_open: bool,
    /// 设置面板当前分类（左侧导航选中项）。
    settings_category: settings_ui::SettingsCategory,
    /// 当前展开的菜单（文件 / 编辑 / 视图 / 帮助）。
    open_menu: Option<menu_bar::MenuKind>,
    /// 标签栏横向滚动（标签过多时滑动 / 滚轮平移，激活标签自动滚入视野）。
    tab_scroll: gpui::ScrollHandle,
    /// 快速打开面板（`Ctrl+P`）。
    quick_open: Option<quick_open::QuickOpenState>,
    /// 跳转到行面板（`Ctrl+G`）。
    goto_line: Option<goto_line::GoToLineState>,
    /// 编辑区域右键菜单。
    editor_menu: Option<editor_menu::EditorMenuState>,
    /// 标签右键菜单（固定 / 关闭）。
    tab_menu: Option<tab_menu::TabMenuState>,
    /// 最近关闭的标签路径（Reopen Closed Editor，LIFO，上限 25）。
    closed_tabs: Vec<PathBuf>,
    /// 右下角轻提示（Toast）。
    toasts: Vec<ToastEntry>,
    next_toast_id: u64,
    /// 用户代码片段（前缀, 模板），新建标签时注入编辑器。
    snippets: Vec<(String, String)>,
    /// Zen 模式：隐藏菜单栏 / 侧栏 / 标签栏 / 面包屑 / 状态栏，只留正文。
    zen: bool,
    /// 键位速查页是否打开。
    keyrefs_open: bool,
    keyrefs_scroll: gpui::ScrollHandle,
    /// 「关于 NextNote」模态是否打开。
    about_open: bool,
    /// 导航历史（Alt+←/→）：返回 / 前进栈。
    nav_back: Vec<NavPos>,
    nav_fwd: Vec<NavPos>,
    /// 分屏状态；`None` = 单 pane。
    split: Option<SplitPane>,
    /// 当前焦点所在 pane（单 pane 时恒为 `Pane::Main`）。
    focused_pane: Pane,
    /// 全局搜索面板（`Ctrl+Shift+F`）。
    global_search: Option<global_search::GlobalSearchState>,
    /// 工具箱面板（`Ctrl+Shift+T`）。
    toolbox: Option<toolbox::ToolboxState>,
    /// 编码选择面板。
    encoding_picker: Option<encoding_picker::EncodingPickerState>,
    /// 语言模式选择面板（Change Language Mode）。
    language_picker: Option<language_picker::LanguagePickerState>,
    /// 命令面板（`Ctrl+Shift+P`）。
    command_palette: Option<command_palette::CommandPaletteState>,
    /// Go to Symbol（`Ctrl+T`）。
    goto_symbol: Option<goto_symbol::GotoSymbolState>,
    /// 文件树侧栏（数据与展开状态）。
    sidebar: sidebar::SidebarState,
    /// 右侧 Git 面板（状态 / 刷新 / 调宽）。
    git_panel: git_panel::GitPanelState,
    /// 侧栏是否显示。
    sidebar_open: bool,
    /// 侧栏当前分区：文件树 / 大纲。
    sidebar_pane: SidebarPane,
    /// 大纲缓存（按标签 + 文档修订号惰性重算）。
    outline: outline::OutlineState,
    /// 大纲列表的滚动位置。
    outline_scroll: gpui::ScrollHandle,
    /// 大纲面板的过滤输入框（懒创建）。
    outline_filter: Option<gpui::Entity<nn_ui::text_input::TextInput>>,
    /// 文件树右键菜单。
    sidebar_menu: Option<sidebar::SidebarMenuState>,
    /// 新建 / 重命名 / 删除对话框。
    sidebar_prompt: Option<sidebar::SidebarPromptState>,
    /// Git 面板丢弃改动的确认弹窗。
    git_confirm: Option<git_panel::GitConfirmState>,
    /// Git 面板的文本输入提示弹窗（重命名分支 / 新建标签）。
    git_prompt: Option<git_panel::GitPromptState>,
    /// Git 更改列表行的右键上下文菜单。
    git_row_menu: Option<git_panel::GitRowMenuState>,
    /// Git 历史提交行的右键上下文菜单。
    git_commit_menu: Option<git_panel::GitCommitMenuState>,
    /// Git 贮藏行的「⋯」菜单。
    git_stash_menu: Option<git_panel::GitStashMenuState>,
    /// 本地有改动、磁盘又被外部修改的文件（浮动提示，不抢焦点）。
    conflicts: Vec<FileConflict>,
    /// 真实窗口自测模式：不写最近文件 / 会话（不污染用户数据）。
    selftest: bool,
}

/// 启动时的恢复提示：上次异常退出留下的、未保存的标签内容。
struct RecoveryPrompt {
    docs: Vec<RecoveryDoc>,
}

/// 不启动 GUI 即可处理的命令行参数。
#[derive(Debug, PartialEq, Eq)]
enum CliAction {
    /// 参数全部当作文件 / 目录路径，正常启动窗口。
    RunFiles,
    /// 打印版本号后退出。
    Version,
    /// 打印用法后退出。
    Help,
}

/// 命令行预扫描：只看 `--version` / `--help`，其余参数原样交给打开文件逻辑。
fn parse_cli(args: &[String]) -> CliAction {
    for arg in args {
        match arg.as_str() {
            "--version" | "-V" => return CliAction::Version,
            "--help" | "-h" => return CliAction::Help,
            _ => {}
        }
    }
    CliAction::RunFiles
}

const CLI_HELP: &str = concat!(
    "NextNote —— 本地优先、GPU 加速的文本 / 代码编辑器\n\n",
    "用法：nextnote [文件或目录…]\n\n",
    "不带参数启动时恢复上次会话；带路径启动时逐个打开为标签。\n",
    "第一个路径若为目录，则作为工作区根（侧栏文件树）。\n\n",
    "选项：\n",
    "  -h, --help       显示本帮助并退出\n",
    "  -V, --version    显示版本号并退出\n\n",
    "环境变量：\n",
    "  NN_LANG=zh|en    界面语言\n",
    "  NN_LOG=debug     日志级别（默认 info）\n",
    "  NN_SELFTEST=<路径>  真实窗口自测（输出报告后退出）\n",
);

fn main() {
    nn_ui::perf::init();
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    match parse_cli(&raw_args) {
        CliAction::Version => {
            println!("nextnote {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        CliAction::Help => {
            print!("{CLI_HELP}");
            return;
        }
        CliAction::RunFiles => {}
    }
    let args: Vec<PathBuf> = raw_args.into_iter().map(PathBuf::from).collect();
    // 界面语言：优先 NN_LANG，其次 POSIX LANG（如 zh_CN.UTF-8 / en_US.UTF-8）。
    // 当前只有中文文案表完整，英文表是机制示范，切过去会看到部分键名——这是
    // 有意为之的「架构先行」状态，见 docs 里的 i18n 说明。
    let lang_hint = std::env::var("NN_LANG")
        .ok()
        .or_else(|| std::env::var("LANG").ok());
    if let Some(hint) = lang_hint {
        i18n::set_lang(i18n::Lang::from_id(&hint));
    }
    // 自测使用独立缓存 + 配置目录：不覆盖用户的会话 / 最近文件 / 恢复快照，
    // 也不读取用户 settings / keybindings / snippets（否则用户偏好会让探针结果漂移）。
    let selftest = std::env::var_os("NN_SELFTEST").is_some();
    if selftest {
        let dir = std::env::temp_dir().join(format!("nextnote-selftest-{}", std::process::id()));
        let _ = storage::override_cache_dir(dir.clone());
        let _ = nn_platform::override_config_dir(dir.join("config"));
    }
    // 日志：在缓存目录确定之后初始化（自测走临时目录，不污染用户日志）。
    logging::init();
    // 崩溃可追溯：panic 位置 + 载荷 + 回溯写入日志目录。
    logging::install_panic_hook();
    tracing::info!("NextNote 启动（selftest={selftest}）");

    Application::new().run(move |cx: &mut App| {
        // 启动顺序骨架继承 nextmd：监视器 → 单实例 → 设置 → 键位 → 开窗
        watcher::init();
        if !single_instance::acquire() {
            if !selftest && !args.is_empty() {
                single_instance::forward_args(&args);
            }
            eprintln!("NextNote 已在运行，已转发文件参数后退出");
            return;
        }
        if !selftest {
            single_instance::start_listener();
        }
        let settings = Settings::load();

        cx.bind_keys(nn_ui::editor::keybindings());
        cx.bind_keys(app_keybindings());
        cx.bind_keys(quick_open_keybindings());
        cx.bind_keys(command_palette_keybindings());
        cx.bind_keys(goto_symbol_keybindings());
        cx.bind_keys(sidebar_prompt_keybindings());
        cx.bind_keys(goto_line_keybindings());
        cx.bind_keys(global_search_keybindings());
        cx.bind_keys(text_input_keybindings());
        apply_keybinding_overrides(cx);

        let session = (!selftest && settings.restore_session)
            .then(storage::load_session)
            .flatten();
        let (initial_tabs, initial_active) = initial_tabs(&args, session.as_ref(), selftest);
        // 恢复快照：启动时不写盘、不清理，等用户在模态框里决定
        let recovery_docs = if selftest {
            Vec::new()
        } else {
            storage::load_recovery_docs()
        };

        let appearance = cx.window_appearance();
        let mode = nn_ui::theme::ThemeMode::from_name(&settings.theme_mode);
        let theme = nn_ui::theme::theme_for_ids(
            &settings.theme_id_dark,
            &settings.theme_id_light,
            mode,
            appearance,
        );
        let (width, height) = session
            .as_ref()
            .map(|s| {
                let (w, h, _) = s.sanitized_window_geometry();
                (w, h)
            })
            .unwrap_or((1100., 760.));
        let bounds = Bounds::centered(None, size(px(width), px(height)), cx);

        let prefs = editor_prefs(&settings);
        let show_line_numbers = settings.show_line_numbers;
        let autosave_delay = settings.autosave_delay();
        // 工作区根：命令行文件所在目录；否则沿用上次会话的工作区；最后退回当前目录
        let first_file_dir = initial_tabs.iter().find_map(|tab| {
            tab.loaded
                .meta
                .path
                .as_deref()
                .and_then(|path| path.parent())
                .map(Path::to_path_buf)
        });
        // 上次会话主动关闭过文件夹（且本次没有命令行文件）→ 保持关闭，不再回退到当前目录。
        let session_closed = session
            .as_ref()
            .map(|session| session.workspace_closed)
            .unwrap_or(false);
        let workspace_root: Option<PathBuf> = if !args.is_empty() {
            first_file_dir
                .or_else(|| {
                    session
                        .as_ref()
                        .and_then(|session| session.workspace_root.clone())
                })
                .or_else(|| std::env::current_dir().ok())
        } else if session_closed {
            None
        } else {
            session
                .as_ref()
                .and_then(|session| session.workspace_root.clone())
                .or(first_file_dir)
                .or_else(|| std::env::current_dir().ok())
        };
        let sidebar_open = session
            .as_ref()
            .map(|session| session.sidebar_open)
            .unwrap_or(true);
        let sidebar_width = session.as_ref().and_then(|session| session.sidebar_width);
        let git_panel_open = session
            .as_ref()
            .is_some_and(|session| session.git_panel_open)
            || std::env::var_os("NN_GIT_PANEL").is_some();

        let root_settings = settings.clone();
        let root_prefs = prefs.clone();
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("NextNote".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                move |window, cx| {
                    let root = cx.new(|cx| Root {
                        tabs: TabSet::new(),
                        next_id: 1,
                        settings: root_settings,
                        prefs: root_prefs,
                        theme,
                        appearance_sub: None,
                        show_line_numbers,
                        autosave_delay,
                        window: None,
                        save_as: None,
                        open_dialog_active: false,
                        recovery: if recovery_docs.is_empty() {
                            None
                        } else {
                            Some(RecoveryPrompt {
                                docs: recovery_docs,
                            })
                        },
                        modal_focus: cx.focus_handle(),
                        sidebar_focus: cx.focus_handle(),
                        git_panel_focus: cx.focus_handle(),
                        git_list_focus: cx.focus_handle(),
                        settings_open: false,
                        settings_category: settings_ui::SettingsCategory::default(),
                        open_menu: None,
                        tab_scroll: gpui::ScrollHandle::new(),
                        quick_open: None,
                        goto_line: None,
                        editor_menu: None,
                        tab_menu: None,
                        closed_tabs: Vec::new(),
                        toasts: Vec::new(),
                        next_toast_id: 0,
                        snippets: snippets::load(),
                        zen: false,
                        keyrefs_open: false,
                        keyrefs_scroll: gpui::ScrollHandle::new(),
                        about_open: false,
                        nav_back: Vec::new(),
                        nav_fwd: Vec::new(),
                        split: None,
                        focused_pane: Pane::Main,
                        global_search: None,
                        toolbox: None,
                        encoding_picker: None,
                        language_picker: None,
                        command_palette: None,
                        goto_symbol: None,
                        sidebar: match workspace_root.clone() {
                            Some(root) => sidebar::SidebarState::new(root, sidebar_width),
                            None => sidebar::SidebarState::without_root(sidebar_width),
                        },
                        git_panel: git_panel::GitPanelState::new(),
                        sidebar_open,
                        sidebar_pane: if git_panel_open {
                            SidebarPane::Git
                        } else {
                            SidebarPane::Files
                        },
                        outline: outline::OutlineState::default(),
                        outline_scroll: gpui::ScrollHandle::new(),
                        outline_filter: None,
                        sidebar_menu: None,
                        sidebar_prompt: None,
                        git_confirm: None,
                        git_prompt: None,
                        git_row_menu: None,
                        git_commit_menu: None,
                        git_stash_menu: None,
                        conflicts: Vec::new(),
                        selftest,
                    });
                    // Root 实体创建之后再建标签并订阅事件（§4.3：在实体构造
                    // 闭包里订阅会绑到尚不存在的实体上而静默失效）。
                    root.update(cx, |root, cx| {
                        root.open_initial(initial_tabs, initial_active, cx);
                        root.start_inbox_poll(cx);
                        if git_panel::is_visible(root) {
                            git_panel::refresh(root, cx);
                        }
                    });
                    // 有待恢复内容时先把焦点从编辑器拿走，避免弹窗期间误输入
                    let modal_focus = root
                        .read(cx)
                        .recovery
                        .is_some()
                        .then(|| root.read(cx).modal_focus.clone());
                    if let Some(handle) = modal_focus {
                        window.focus(&handle);
                    } else if let Some(editor) = root.read(cx).active_editor() {
                        editor.read(cx).focus(window);
                    }
                    let title = root.read(cx).window_title(cx);
                    window.set_window_title(&title);
                    root
                },
            )
            .unwrap();

        let any: AnyWindowHandle = window.into();
        let root_entity = window
            .update(cx, |root, window, cx| {
                root.window = Some(any);
                root.observe_appearance(window, cx);
                cx.entity()
            })
            .unwrap();

        // 外部修改检测：watcher 事件触发即时扫描，兜底每 ~1.2s 轮询一次。
        // 扫描只比较 mtime + 长度；干净文档自动重载，脏文档弹冲突面板。
        let poll_root = root_entity.clone();
        cx.spawn(async move |cx| {
            let mut last_event = watcher::epochs().0;
            let mut last_self = watcher::epochs().1;
            let mut ticks = 0u32;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                ticks = ticks.wrapping_add(1);
                let (event, self_epoch) = watcher::epochs();
                let external = event != last_event && self_epoch == last_self;
                if event == last_event && !ticks.is_multiple_of(4) {
                    continue;
                }
                last_event = event;
                last_self = self_epoch;
                // 外部事件即时刷新文件树；固定节奏兜底 watcher 漏报。
                // git 刷新仅在外部事件或约 12s 兜底时触发，避免面板可见期间
                // 每 2.4s 无条件跑 status + 两次全仓库 numstat。
                let refresh_tree = external || ticks.is_multiple_of(40);
                if poll_root
                    .update(cx, |root, cx| root.check_external_changes(refresh_tree, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        // 关窗：同步保存会话（打开的文件、光标 / 滚动、窗口几何）
        let close_root = root_entity.clone();
        window
            .update(cx, |_, win, cx| {
                win.on_window_should_close(cx, move |win, cx| {
                    let size_opt: Option<(f32, f32)> = match win.window_bounds() {
                        WindowBounds::Windowed(b) => {
                            Some((f32::from(b.size.width), f32::from(b.size.height)))
                        }
                        _ => None,
                    };
                    close_root.update(cx, |root, cx| {
                        let (width, height) = size_opt.unzip();
                        root.save_session(width, height, cx)
                    });
                    // 性能埋点：关窗时输出汇总（NN_PERF 开启时）。
                    nn_ui::perf::report("window-close");
                    true
                });
            })
            .unwrap();

        // 截图 / 自动化钩子：启动后直接对恢复提示执行某个动作（与 NN_FIND 同类）
        if let Ok(action) = std::env::var("NN_RECOVERY_ACTION") {
            window
                .update(cx, |root, window, cx| match action.as_str() {
                    "restore" => root.restore_all_recovery(window, cx),
                    "discard" => root.discard_recovery(window, cx),
                    other => eprintln!("未知 NN_RECOVERY_ACTION: {other}"),
                })
                .unwrap();
        }

        // 截图 / 自动化钩子：启动后折叠全部可折叠区域
        if std::env::var_os("NN_FOLD").is_some() {
            window
                .update(cx, |root, window, cx| {
                    if let Some(editor) = root.active_editor() {
                        editor.read(cx).focus(window);
                        window.dispatch_action(Box::new(nn_ui::editor::FoldAll), cx);
                    }
                })
                .unwrap();
        }

        // 截图 / 自动化钩子：启动后直接打开编码选择面板
        if std::env::var_os("NN_ENCODING").is_some() {
            window
                .update(cx, |root, window, cx| {
                    encoding_picker::open(root, window, cx)
                })
                .unwrap();
        }

        // 截图 / 自动化钩子：启动后直接打开快速打开面板
        if std::env::var_os("NN_QUICK_OPEN").is_some() {
            window.update(cx, quick_open::open).unwrap();
        }

        // 截图 / 自动化钩子：启动后直接打开设置面板
        if std::env::var_os("NN_SETTINGS").is_some() {
            window
                .update(cx, |root, window, cx| root.open_settings(window, cx))
                .unwrap();
        }

        // 截图 / 自动化钩子：启动后侧栏切到大纲
        if std::env::var_os("NN_OUTLINE").is_some() {
            window
                .update(cx, |root, _window, cx| {
                    root.set_sidebar_pane(SidebarPane::Outline, cx);
                })
                .unwrap();
        }

        // 截图 / 自动化钩子：启动后直接进入左右分屏
        if std::env::var_os("NN_SPLIT").is_some() {
            window
                .update(cx, |root, window, cx| {
                    // NN_SPLIT=1 左右分屏，NN_SPLIT=vertical 上下分屏
                    let axis = if std::env::var("NN_SPLIT")
                        .is_ok_and(|value| value.eq_ignore_ascii_case("vertical"))
                    {
                        SplitAxis::Vertical
                    } else {
                        SplitAxis::Horizontal
                    };
                    root.toggle_split(axis, window, cx)
                })
                .unwrap();
        }

        // 截图 / 自动化钩子：启动后展开某个菜单
        if let Ok(menu) = std::env::var("NN_MENU") {
            let kind = match menu.to_ascii_lowercase().as_str() {
                "file" | "文件" => Some(menu_bar::MenuKind::File),
                "edit" | "编辑" => Some(menu_bar::MenuKind::Edit),
                "text" | "文本" => Some(menu_bar::MenuKind::Text),
                "view" | "视图" => Some(menu_bar::MenuKind::View),
                "help" | "帮助" => Some(menu_bar::MenuKind::Help),
                other => {
                    eprintln!("未知 NN_MENU: {other}");
                    None
                }
            };
            window
                .update(cx, |root, _, cx| {
                    root.open_menu = kind;
                    cx.notify();
                })
                .unwrap();
        }

        // 截图模式：打开文件后直接打开查找面板并填入查询（供视觉验证）
        if let Ok(query) = std::env::var("NN_FIND")
            && let Some(editor) = window
                .update(cx, |root, _, _| root.active_editor())
                .unwrap()
        {
            editor.update(cx, |editor, cx| {
                editor.open_search(cx);
                editor.set_search_query(&query, cx);
            });
        }

        // 自测模式：在真实 Wayland/X11 窗口里跑按键序列，验证"按键 → 文档变化"
        // 的完整链路（含输入处理器注册、焦点、keymap）。结果写入文件后退出。
        if selftest {
            let report_path =
                std::env::var("NN_SELFTEST").unwrap_or_else(|_| "/tmp/nn-selftest.txt".into());
            selftest::run(window, root_entity.clone(), report_path, cx);
        }
    });
}

/// 应用级键位（上下文 `Root`，编辑器聚焦时作为祖先上下文同样生效）。
/// 把 `config_dir/keybindings.json` 里的用户覆盖应用到应用级（Root 上下文）动作。
///
/// 格式：`[{"keys": "ctrl-shift-u", "action": "save"}]`。按键字符串交给 gpui 解析。
/// 采用「叠加」策略（在默认键位之后追加）；同一按键在文件中重复则跳过并告警，
/// 未知动作名忽略并告警，JSON 损坏则整体忽略——任何情况下都不 panic、不影响启动。
fn apply_keybinding_overrides(cx: &mut App) {
    let path = nn_platform::config_dir().join("keybindings.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let Ok(entries) = serde_json::from_str::<Vec<serde_json::Value>>(&text) else {
        tracing::warn!("keybindings.json 解析失败，已忽略");
        return;
    };
    const C: Option<&str> = Some("Root");
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out: Vec<KeyBinding> = Vec::new();
    for entry in &entries {
        let (Some(keys), Some(action)) = (
            entry.get("keys").and_then(|v| v.as_str()),
            entry.get("action").and_then(|v| v.as_str()),
        ) else {
            continue;
        };
        if !seen.insert(keys.to_lowercase()) {
            tracing::warn!(keys, "keybindings.json 中重复按键，已跳过");
            continue;
        }
        match app_action_binding(keys, action, C) {
            Some(binding) => out.push(binding),
            None => tracing::warn!(action, "keybindings.json 中未知动作，已跳过"),
        }
    }
    if !out.is_empty() {
        let count = out.len();
        cx.bind_keys(out);
        tracing::info!(count, "已应用 keybindings.json 覆盖");
    }
}

/// 动作名 → 应用级动作绑定（仅 Root 上下文；便于单测）。
fn app_action_binding(keys: &str, action: &str, ctx: Option<&str>) -> Option<KeyBinding> {
    let binding = match action {
        "new_tab" => KeyBinding::new(keys, NewTab, ctx),
        "close_tab" => KeyBinding::new(keys, CloseTab, ctx),
        "save" => KeyBinding::new(keys, SaveActive, ctx),
        "save_all" => KeyBinding::new(keys, SaveAll, ctx),
        "save_as" => KeyBinding::new(keys, SaveAs, ctx),
        "reopen_closed" => KeyBinding::new(keys, ReopenClosedTab, ctx),
        "nav_back" => KeyBinding::new(keys, NavBack, ctx),
        "nav_forward" => KeyBinding::new(keys, NavForward, ctx),
        "command_palette" => KeyBinding::new(keys, CommandPalette, ctx),
        "goto_symbol" => KeyBinding::new(keys, GotoSymbol, ctx),
        "quick_open" => KeyBinding::new(keys, QuickOpen, ctx),
        "global_search" => KeyBinding::new(keys, GlobalSearch, ctx),
        "toggle_toolbox" => KeyBinding::new(keys, ToggleToolbox, ctx),
        "toggle_git_panel" => KeyBinding::new(keys, ToggleGitPanel, ctx),
        "toggle_settings" => KeyBinding::new(keys, ToggleSettings, ctx),
        "zoom_in" => KeyBinding::new(keys, ZoomIn, ctx),
        "zoom_out" => KeyBinding::new(keys, ZoomOut, ctx),
        "zoom_reset" => KeyBinding::new(keys, ZoomReset, ctx),
        "toggle_word_wrap" => KeyBinding::new(keys, ToggleWordWrap, ctx),
        "quit" => KeyBinding::new(keys, QuitApp, ctx),
        _ => return None,
    };
    Some(binding)
}

fn app_keybindings() -> Vec<KeyBinding> {
    const C: Option<&str> = Some("Root");
    vec![
        KeyBinding::new("secondary-n", NewTab, C),
        KeyBinding::new("secondary-o", OpenTab, C),
        KeyBinding::new("secondary-w", CloseTab, C),
        KeyBinding::new("secondary-tab", NextTab, C),
        KeyBinding::new("secondary-shift-tab", PrevTab, C),
        KeyBinding::new("secondary-shift-s", SaveAs, C),
        // 标点键要同时绑「字符」与「名称」两种写法：Linux 上 OS 发送的是字面字符
        // （`Keysym::comma => ","`），而名称写法在某些平台 / 输入法下才匹配。
        KeyBinding::new("secondary-,", ToggleSettings, C),
        KeyBinding::new("secondary-comma", ToggleSettings, C),
        KeyBinding::new("secondary-p", QuickOpen, C),
        KeyBinding::new("secondary-shift-p", CommandPalette, C),
        KeyBinding::new("secondary-t", GotoSymbol, C),
        KeyBinding::new("secondary-g", GoToLine, C),
        KeyBinding::new("secondary-shift-f", GlobalSearch, C),
        KeyBinding::new("secondary-shift-t", ToggleToolbox, C),
        KeyBinding::new("secondary-shift-g", ToggleGitPanel, C),
        KeyBinding::new("secondary-enter", ToolboxRun, C),
        KeyBinding::new("secondary-b", ToggleSidebar, C),
        KeyBinding::new("secondary-shift-e", FocusSidebar, C),
        // 侧栏切到大纲（再按一次切回文件树）
        KeyBinding::new("secondary-shift-o", ToggleOutline, C),
        // 侧栏获得焦点后的树导航（只在该上下文生效，不影响编辑器）
        KeyBinding::new("up", SidebarUp, Some("Sidebar")),
        KeyBinding::new("down", SidebarDown, Some("Sidebar")),
        KeyBinding::new("left", SidebarLeft, Some("Sidebar")),
        KeyBinding::new("right", SidebarRight, Some("Sidebar")),
        KeyBinding::new("enter", SidebarActivate, Some("Sidebar")),
        KeyBinding::new("escape", SidebarEscape, Some("Sidebar")),
        KeyBinding::new("escape", EditorMenuCancel, Some("EditorMenu")),
        KeyBinding::new("escape", GitConfirmCancel, Some("GitConfirm")),
        KeyBinding::new("up", GitHistoryUp, Some("GitList")),
        KeyBinding::new("down", GitHistoryDown, Some("GitList")),
        KeyBinding::new("shift-up", GitHistoryRangeUp, Some("GitList")),
        KeyBinding::new("shift-down", GitHistoryRangeDown, Some("GitList")),
        KeyBinding::new("enter", GitHistoryOpen, Some("GitList")),
        KeyBinding::new("escape", GitHistoryCancel, Some("GitList")),
        KeyBinding::new("space", GitToggleStage, Some("GitList")),
        KeyBinding::new("delete", GitDiscardSelected, Some("GitList")),
        // 提交框 / 面板上下文内 Ctrl+Enter 提交（覆盖全局 ToolboxRun）。
        KeyBinding::new("secondary-enter", GitCommit, Some("GitPanel")),
        // 全局保存：焦点在查找框 / 状态栏时也能保存（编辑器内仍由 CodeEditor 处理）
        // 分屏：Ctrl+\ 拆分 / 取消，Ctrl+1 / Ctrl+2 切焦点
        // 注意：Linux 上 `\` 键产生的 key 是字面量 "\\"，不是 "backslash"
        // （gpui `platform/linux/platform.rs` 的 `Keystroke::from_xkb`），
        // 写成 "secondary-backslash" 永远匹配不上。
        KeyBinding::new("secondary-\\", ToggleSplit, C),
        // 按住 Shift 时 `\` 的 keysym 变成 bar，key 是 "|"（同表 `Keysym::bar => "|"`），
        // 所以上下分屏要绑 "secondary-|" 而不是 "secondary-shift-\\"。
        KeyBinding::new("secondary-shift-|", ToggleSplitVertical, C),
        KeyBinding::new("secondary-shift-x", SwapPanes, C),
        KeyBinding::new("secondary-1", FocusMainPane, C),
        KeyBinding::new("secondary-2", FocusSplitPane, C),
        KeyBinding::new("secondary-s", SaveActive, C),
        KeyBinding::new("secondary-alt-s", SaveAll, C),
        KeyBinding::new("secondary-alt-t", ReopenClosedTab, C),
        KeyBinding::new("secondary-alt-left", NavBack, C),
        KeyBinding::new("secondary-alt-right", NavForward, C),
        KeyBinding::new("secondary-q", QuitApp, C),
        KeyBinding::new("secondary-equal", ZoomIn, C),
        KeyBinding::new("secondary-=", ZoomIn, C),
        KeyBinding::new("secondary-minus", ZoomOut, C),
        KeyBinding::new("secondary--", ZoomOut, C),
        KeyBinding::new("secondary-0", ZoomReset, C),
        KeyBinding::new("alt-z", ToggleWordWrap, C),
        KeyBinding::new("f11", ToggleFullscreen, C),
        KeyBinding::new("f12", ToggleZen, C),
        // 菜单加速键（与常见桌面应用一致）
        KeyBinding::new("alt-f", OpenMenuFile, C),
        KeyBinding::new("alt-e", OpenMenuEdit, C),
        KeyBinding::new("alt-t", OpenMenuText, C),
        KeyBinding::new("alt-v", OpenMenuView, C),
        KeyBinding::new("alt-h", OpenMenuHelp, C),
    ]
}

/// 全局搜索面板的键位：搜索框编辑 + Enter 执行 / 打开 + Esc 关闭。
fn global_search_keybindings() -> Vec<KeyBinding> {
    const C: Option<&str> = Some("GlobalSearch");
    use nn_ui::text_input as ti;
    vec![
        KeyBinding::new("enter", GlobalSearchAccept, C),
        KeyBinding::new("escape", GlobalSearchCancel, C),
        KeyBinding::new("up", ti::Up, C),
        KeyBinding::new("down", ti::Down, C),
        KeyBinding::new("backspace", ti::Backspace, C),
        KeyBinding::new("delete", ti::Delete, C),
        KeyBinding::new("left", ti::Left, C),
        KeyBinding::new("right", ti::Right, C),
        KeyBinding::new("secondary-a", ti::SelectAll, C),
        KeyBinding::new("secondary-c", ti::Copy, C),
        KeyBinding::new("secondary-x", ti::Cut, C),
        KeyBinding::new("secondary-v", ti::Paste, C),
    ]
}

/// 通用 `TextInput` 键位：让任何面板里的单行输入框都能退格 / 删除 / 移动光标 / 复制粘贴。
///
/// `TextInput` 上下文比外层 `GitList` / `GitPanel` 更深，输入框聚焦时会覆盖列表导航键
/// （如 Delete=丢弃改动）；列表自身聚焦时不含 `TextInput`，导航键不受影响。
/// 不绑定 Enter / Esc，避免盖掉各面板自己的提交 / 关闭语义（GlobalSearch 等）。
fn text_input_keybindings() -> Vec<KeyBinding> {
    const C: Option<&str> = Some("TextInput");
    use nn_ui::text_input as ti;
    vec![
        KeyBinding::new("backspace", ti::Backspace, C),
        KeyBinding::new("delete", ti::Delete, C),
        KeyBinding::new("left", ti::Left, C),
        KeyBinding::new("right", ti::Right, C),
        KeyBinding::new("up", ti::Up, C),
        KeyBinding::new("down", ti::Down, C),
        KeyBinding::new("shift-left", ti::SelectLeft, C),
        KeyBinding::new("shift-right", ti::SelectRight, C),
        KeyBinding::new("home", ti::Home, C),
        KeyBinding::new("end", ti::End, C),
        KeyBinding::new("secondary-a", ti::SelectAll, C),
        KeyBinding::new("secondary-c", ti::Copy, C),
        KeyBinding::new("secondary-x", ti::Cut, C),
        KeyBinding::new("secondary-v", ti::Paste, C),
    ]
}

/// 快速打开面板的键位：编辑 / 上下选择 / Enter 打开 / Esc 关闭。
///
/// 只在 `QuickOpen` 上下文生效，查找栏与编辑器不受影响。
fn quick_open_keybindings() -> Vec<KeyBinding> {
    const C: Option<&str> = Some("QuickOpen");
    use nn_ui::text_input as ti;
    vec![
        KeyBinding::new("enter", QuickOpenAccept, C),
        KeyBinding::new("escape", QuickOpenCancel, C),
        KeyBinding::new("up", ti::Up, C),
        KeyBinding::new("down", ti::Down, C),
        KeyBinding::new("backspace", ti::Backspace, C),
        KeyBinding::new("delete", ti::Delete, C),
        KeyBinding::new("left", ti::Left, C),
        KeyBinding::new("right", ti::Right, C),
        KeyBinding::new("shift-left", ti::SelectLeft, C),
        KeyBinding::new("shift-right", ti::SelectRight, C),
        KeyBinding::new("home", ti::Home, C),
        KeyBinding::new("end", ti::End, C),
        KeyBinding::new("secondary-a", ti::SelectAll, C),
        KeyBinding::new("secondary-c", ti::Copy, C),
        KeyBinding::new("secondary-x", ti::Cut, C),
        KeyBinding::new("secondary-v", ti::Paste, C),
    ]
}

/// 侧栏文件操作对话框的键位：Enter 确认 / Esc 取消 + 单行输入编辑。
fn goto_symbol_keybindings() -> Vec<KeyBinding> {
    const C: Option<&str> = Some("GotoSymbol");
    use nn_ui::text_input as ti;
    vec![
        KeyBinding::new("enter", GotoSymbolAccept, C),
        KeyBinding::new("escape", GotoSymbolCancel, C),
        KeyBinding::new("up", ti::Up, C),
        KeyBinding::new("down", ti::Down, C),
        KeyBinding::new("backspace", ti::Backspace, C),
        KeyBinding::new("delete", ti::Delete, C),
        KeyBinding::new("left", ti::Left, C),
        KeyBinding::new("right", ti::Right, C),
        KeyBinding::new("shift-left", ti::SelectLeft, C),
        KeyBinding::new("shift-right", ti::SelectRight, C),
        KeyBinding::new("home", ti::Home, C),
        KeyBinding::new("end", ti::End, C),
        KeyBinding::new("secondary-a", ti::SelectAll, C),
        KeyBinding::new("secondary-c", ti::Copy, C),
        KeyBinding::new("secondary-x", ti::Cut, C),
        KeyBinding::new("secondary-v", ti::Paste, C),
    ]
}

fn command_palette_keybindings() -> Vec<KeyBinding> {
    const C: Option<&str> = Some("CommandPalette");
    use nn_ui::text_input as ti;
    vec![
        KeyBinding::new("enter", CommandPaletteAccept, C),
        KeyBinding::new("escape", CommandPaletteCancel, C),
        KeyBinding::new("up", ti::Up, C),
        KeyBinding::new("down", ti::Down, C),
        KeyBinding::new("backspace", ti::Backspace, C),
        KeyBinding::new("delete", ti::Delete, C),
        KeyBinding::new("left", ti::Left, C),
        KeyBinding::new("right", ti::Right, C),
        KeyBinding::new("shift-left", ti::SelectLeft, C),
        KeyBinding::new("shift-right", ti::SelectRight, C),
        KeyBinding::new("home", ti::Home, C),
        KeyBinding::new("end", ti::End, C),
        KeyBinding::new("secondary-a", ti::SelectAll, C),
        KeyBinding::new("secondary-c", ti::Copy, C),
        KeyBinding::new("secondary-x", ti::Cut, C),
        KeyBinding::new("secondary-v", ti::Paste, C),
    ]
}

fn sidebar_prompt_keybindings() -> Vec<KeyBinding> {
    const C: Option<&str> = Some("SidebarPrompt");
    use nn_ui::text_input as ti;
    vec![
        KeyBinding::new("enter", SidebarPromptAccept, C),
        KeyBinding::new("escape", SidebarPromptCancel, C),
        KeyBinding::new("backspace", ti::Backspace, C),
        KeyBinding::new("delete", ti::Delete, C),
        KeyBinding::new("left", ti::Left, C),
        KeyBinding::new("right", ti::Right, C),
        KeyBinding::new("shift-left", ti::SelectLeft, C),
        KeyBinding::new("shift-right", ti::SelectRight, C),
        KeyBinding::new("home", ti::Home, C),
        KeyBinding::new("end", ti::End, C),
        KeyBinding::new("secondary-a", ti::SelectAll, C),
        KeyBinding::new("secondary-c", ti::Copy, C),
        KeyBinding::new("secondary-x", ti::Cut, C),
        KeyBinding::new("secondary-v", ti::Paste, C),
    ]
}

/// 跳转到行面板的键位。
fn goto_line_keybindings() -> Vec<KeyBinding> {
    const C: Option<&str> = Some("GoToLine");
    use nn_ui::text_input as ti;
    vec![
        KeyBinding::new("enter", GoToLineAccept, C),
        KeyBinding::new("escape", GoToLineCancel, C),
        KeyBinding::new("backspace", ti::Backspace, C),
        KeyBinding::new("delete", ti::Delete, C),
        KeyBinding::new("left", ti::Left, C),
        KeyBinding::new("right", ti::Right, C),
        KeyBinding::new("shift-left", ti::SelectLeft, C),
        KeyBinding::new("shift-right", ti::SelectRight, C),
        KeyBinding::new("home", ti::Home, C),
        KeyBinding::new("end", ti::End, C),
        KeyBinding::new("secondary-a", ti::SelectAll, C),
        KeyBinding::new("secondary-c", ti::Copy, C),
        KeyBinding::new("secondary-x", ti::Cut, C),
        KeyBinding::new("secondary-v", ti::Paste, C),
    ]
}

/// 启动时要打开的标签（读盘结果 + 待恢复视图位置）。
struct InitialTab {
    loaded: LoadedFile,
    /// (行, 列, 首个可见行)，均 0 起。
    view: Option<(usize, usize, usize)>,
    /// 从会话恢复的固定标记（CLI / 演示标签恒为 false）。
    pinned: bool,
    /// 从会话恢复的书签行（0 起逻辑行）。
    bookmarks: Vec<usize>,
}

/// 决定启动时打开哪些标签：自测 → CLI 路径 → 会话 → 演示文本。
fn initial_tabs(
    args: &[PathBuf],
    session: Option<&SessionState>,
    selftest: bool,
) -> (Vec<InitialTab>, usize) {
    if selftest {
        return (vec![InitialTab::plain(blank_file())], 0);
    }
    if !args.is_empty() {
        let mut tabs = Vec::new();
        for path in args {
            match load_path(path) {
                Ok(loaded) => tabs.push(InitialTab::plain(loaded)),
                Err(err) => eprintln!("读取失败 {path:?}: {err}"),
            }
        }
        if !tabs.is_empty() {
            return (tabs, 0);
        }
        return (vec![InitialTab::plain(demo())], 0);
    }
    if let Some(session) = session {
        let entries = session.restore_entries();
        let pinned = session.restore_pinned();
        let active = session
            .active_tab_index()
            .min(entries.len().saturating_sub(1));
        let mut tabs = Vec::new();
        for (index, (path, view)) in entries.into_iter().enumerate() {
            let bookmarks = session
                .tabs
                .iter()
                .find(|tab| tab.path == path)
                .map(|tab| tab.bookmarks.clone())
                .unwrap_or_default();
            match load_path(&path) {
                Ok(loaded) => tabs.push(InitialTab {
                    loaded,
                    view: Some(view),
                    pinned: pinned.get(index).copied().unwrap_or(false),
                    bookmarks,
                }),
                Err(err) => eprintln!("恢复失败 {path:?}: {err}"),
            }
        }
        if !tabs.is_empty() {
            let active = active.min(tabs.len() - 1);
            return (tabs, active);
        }
    }
    (vec![InitialTab::plain(demo())], 0)
}

impl InitialTab {
    fn plain(loaded: LoadedFile) -> Self {
        Self {
            loaded,
            view: None,
            pinned: false,
            bookmarks: Vec::new(),
        }
    }
}

/// Settings → 编辑器偏好。
fn editor_prefs(settings: &Settings) -> EditorPrefs {
    EditorPrefs {
        font_family: settings.font_family.clone(),
        font_size: settings.font_size,
        line_height: settings.line_height,
        tab_width: settings.tab_width,
        insert_spaces: settings.insert_spaces,
        word_wrap: settings.word_wrap,
        wrap_hanging_indent: settings.wrap_hanging_indent,
        show_whitespace: settings.show_whitespace,
        show_trailing_whitespace: settings.show_trailing_whitespace,
        show_ruler: settings.show_ruler,
        ruler_column: settings.ruler_column,
        font_ligatures: settings.font_ligatures,
        font_fallbacks: settings.font_fallbacks.clone(),
        show_current_line: settings.show_current_line,
        show_minimap: settings.show_minimap,
        cursor_blink: settings.cursor_blink,
    }
}

impl Root {
    // ---- 标签生命周期 ----

    fn active_editor(&self) -> Option<Entity<CodeEditor>> {
        self.tabs.active_item().map(|tab| tab.editor.clone())
    }

    fn tab_index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|entry| entry.item.id == id)
    }

    /// 创建编辑器实体并订阅其事件（调用方负责放进 `TabSet`）。
    fn make_tab(&mut self, loaded: LoadedFile, cx: &mut Context<Self>) -> Tab {
        let id = self.next_id;
        self.next_id += 1;
        let LoadedFile { doc, meta, warning } = loaded;
        let stamp = meta.path.as_deref().and_then(FileStamp::read);
        let theme = self.theme;
        let prefs = self.prefs.clone();
        let show_line_numbers = self.show_line_numbers;
        // 打开时按文件内容识别缩进风格（覆盖全局 Tab 设置，不写回全局）
        let detected_indent = {
            let text = doc.text();
            detect_indentation(&text)
        };
        let snippets = self.snippets.clone();
        let editor = cx.new(|cx| {
            let mut editor = CodeEditor::new(doc, meta, theme, cx);
            editor.set_prefs(prefs, cx);
            editor.set_show_line_numbers(show_line_numbers, cx);
            editor.set_detected_indent(detected_indent, cx);
            editor.set_snippets(snippets, cx);
            // 由 app 层统一底部状态栏承载文件信息，关闭编辑器自带信息条避免双条。
            editor.set_show_info_bar(false, cx);
            if let Some(warning) = warning {
                editor.set_status(warning, cx);
            }
            editor
        });
        cx.subscribe(
            &editor,
            move |root: &mut Root, _editor, event: &EditorEvent, cx| {
                root.on_editor_event(id, event, cx);
            },
        )
        .detach();
        Tab {
            id,
            editor,
            autosave_task: None,
            stamp,
            title: None,
        }
    }

    /// 启动装载：按顺序建标签、恢复视图位置，最后激活指定标签。
    fn open_initial(&mut self, tabs: Vec<InitialTab>, active: usize, cx: &mut Context<Self>) {
        for item in tabs {
            if let Some(path) = item.loaded.meta.path.clone()
                && let Some(index) = self.tabs.find_path(&path)
            {
                self.tabs.activate(index);
                continue;
            }
            let tab = self.make_tab(item.loaded, cx);
            if let Some((line, col, scroll)) = item.view {
                tab.editor.update(cx, |editor, cx| {
                    editor.restore_cursor(line, col, cx);
                    editor.set_scroll_line(scroll, cx);
                });
            }
            if !item.bookmarks.is_empty() {
                let bookmarks = item.bookmarks.clone();
                tab.editor.update(cx, |editor, cx| {
                    editor.set_bookmark_lines(bookmarks, cx);
                });
            }
            let path = tab.editor.read(cx).meta().path.clone();
            let index = self.tabs.push(path, tab);
            // 会话里固定的标签恢复固定态：直接置位而非走 set_pinned，
            // 避免逐个重排（顺序已由会话快照保证）。
            if item.pinned
                && let Some(entry) = self.tabs.get_mut(index)
            {
                entry.pinned = true;
            }
        }
        if self.tabs.is_empty() {
            self.push_untitled(cx);
        } else {
            self.tabs.activate(active);
        }
        if let Some(path) = self
            .active_editor()
            .and_then(|editor| editor.read(cx).meta().path.clone())
        {
            self.sidebar.reveal(&path);
        }
    }

    /// 新增未命名标签并激活，返回其 id。
    fn push_untitled(&mut self, cx: &mut Context<Self>) -> u64 {
        let tab = self.make_tab(blank_file(), cx);
        let id = tab.id;
        self.tabs.push(None, tab);
        self.tab_scroll.scroll_to_item(self.tabs.active_index());
        id
    }

    /// 在编辑区打开一个只读 diff 标签（Git 提交 / 文件差异预览）。
    pub(crate) fn open_diff_tab(
        &mut self,
        title: String,
        content: String,
        cx: &mut Context<Self>,
    ) -> u64 {
        // 同名 diff 标签已存在则直接聚焦，避免反复点同一提交堆出多个标签。
        let existing = self
            .tabs
            .iter()
            .position(|entry| entry.item.title.as_deref() == Some(title.as_str()));
        if let Some(index) = existing {
            self.tabs.activate(index);
            let id = self.tabs.active_item().map(|tab| tab.id).unwrap_or(0);
            self.tab_scroll.scroll_to_item(self.tabs.active_index());
            return id;
        }
        let meta = DocumentMeta {
            path: None,
            encoding: EncodingId::Utf8,
            eol: LineEnding::Lf,
            language: detect_language("diff.patch", ""),
        };
        let loaded = LoadedFile {
            doc: TextDocument::new(&content),
            meta,
            warning: None,
        };
        let mut tab = self.make_tab(loaded, cx);
        tab.title = Some(title);
        tab.editor
            .update(cx, |editor, cx| editor.set_read_only(true, cx));
        let id = tab.id;
        self.tabs.push(None, tab);
        self.tab_scroll.scroll_to_item(self.tabs.active_index());
        cx.notify();
        id
    }

    /// 打开路径：已打开则聚焦；读盘失败只报状态，不建标签。
    pub(crate) fn open_path(&mut self, path: PathBuf, cx: &mut Context<Self>) -> bool {
        self.record_nav(cx);
        if let Some(index) = self.tabs.find_path(&path) {
            self.tabs.activate(index);
            return true;
        }
        match load_path(&path) {
            Ok(loaded) => {
                let tab = self.make_tab(loaded, cx);
                self.tabs.push(Some(path.clone()), tab);
                self.tab_scroll.scroll_to_item(self.tabs.active_index());
                self.sidebar.reveal(&path);
                if !self.selftest {
                    let _ = storage::push_recent(&path);
                }
                true
            }
            Err(err) => {
                if let Some(editor) = self.active_editor() {
                    editor.update(cx, |editor, cx| {
                        editor.set_status(format!("打开失败：{err}"), cx)
                    });
                }
                self.toast(format!("打开失败：{err}"), ToastKind::Error, cx);
                false
            }
        }
    }

    /// 分屏分隔条：拖动调宽（与侧栏同一套拖拽模式，起点存状态里跨帧）。
    fn render_split_divider(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = self.theme;
        let horizontal = self
            .split
            .is_none_or(|split| split.axis == SplitAxis::Horizontal);
        let mut divider = gpui::div()
            .id("split-divider")
            .flex_none()
            .bg(rgb(theme.overlay));
        divider = if horizontal {
            // 左右分屏：竖直细条，光标提示左右拉
            divider
                .w(px(5.))
                .h_full()
                .cursor(CursorStyle::ResizeLeftRight)
        } else {
            // 上下分屏：水平细条，光标提示上下拉
            divider.h(px(5.)).w_full().cursor(CursorStyle::ResizeUpDown)
        };
        divider
            .hover(|style| style.bg(rgb(theme.blue)))
            .on_drag_move(cx.listener(
                |root, event: &DragMoveEvent<SplitDividerDrag>, window, cx| {
                    let Some(split) = root.split else {
                        return;
                    };
                    let bounds = window.bounds();
                    let ratio = match split.axis {
                        SplitAxis::Horizontal => {
                            let x = f32::from(event.event.position.x) - f32::from(bounds.origin.x);
                            x / f32::from(bounds.size.width).max(1.0)
                        }
                        SplitAxis::Vertical => {
                            let y = f32::from(event.event.position.y) - f32::from(bounds.origin.y);
                            y / f32::from(bounds.size.height).max(1.0)
                        }
                    };
                    if let Some(split) = root.split.as_mut() {
                        split.ratio = ratio.clamp(0.2, 0.8);
                    }
                    cx.notify();
                },
            ))
            .on_drag(SplitDividerDrag, |_, _, _, cx| cx.new(|_| TabDragGhost))
            .into_any_element()
    }
    // ---- 大纲 ----

    /// 跳到大纲条目所在行（点击大纲列表用）。
    fn jump_to_outline_line(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.record_nav(cx);
        let Some(editor) = self.focused_editor() else {
            return;
        };
        editor.update(cx, |editor, cx| {
            editor.restore_cursor(line, 0, cx);
            editor.ensure_cursor_visible();
        });
        editor.read(cx).focus(window);
        cx.notify();
    }

    /// 按活动标签重算大纲缓存（标签或文档修订号变了才真正计算）。
    fn refresh_outline(&mut self, cx: &App) {
        let Some(tab) = self.tabs.active_item() else {
            self.outline = outline::OutlineState::default();
            return;
        };
        let (tab_id, epoch, text, language_id, tab_width) = {
            let editor = tab.editor.read(cx);
            (
                tab.id,
                editor.edit_epoch(),
                editor.text(),
                editor.meta().language.id.to_string(),
                editor.prefs().tab_width,
            )
        };
        self.outline
            .refresh(Some(tab_id), epoch, &text, &language_id, tab_width);
    }

    /// 仅在缓存过期时才刷新大纲（面包屑需要，但避免每帧拷贝全文）。
    fn ensure_outline(&mut self, cx: &App) {
        let Some(tab) = self.tabs.active_item() else {
            return;
        };
        let (tab_id, epoch) = {
            let editor = tab.editor.read(cx);
            (tab.id, editor.edit_epoch())
        };
        if !self.outline.matches(Some(tab_id), epoch) {
            self.refresh_outline(cx);
        }
    }

    /// 当前活动标签的面包屑文本（根 → 光标所在符号，最多 4 层）。
    /// 面包屑分段（行号 + 标签），供可点击跳转。
    fn breadcrumb_targets(&self, cx: &App) -> Vec<(usize, String)> {
        let Some(editor) = self.active_editor() else {
            return Vec::new();
        };
        let cursor = editor.read(cx).cursor_line();
        outline::breadcrumb_targets(self.outline.items(), cursor)
    }

    /// 切换侧栏分区（文件树 / 大纲），并顺带刷新大纲。
    fn set_sidebar_pane(&mut self, pane: SidebarPane, cx: &mut Context<Self>) {
        if self.sidebar_pane == pane {
            self.sidebar_open = true;
            cx.notify();
            return;
        }
        self.sidebar_pane = pane;
        match pane {
            SidebarPane::Outline => self.refresh_outline(cx),
            SidebarPane::Git => {
                if self.git_panel.needs_refresh() {
                    git_panel::refresh(self, cx);
                }
            }
            SidebarPane::Files => {}
        }
        self.sidebar_open = true;
        cx.notify();
    }
    // ---- 分屏 ----

    /// 副 pane 当前显示的编辑器（未分屏 / 标签已关闭时为 None）。
    fn split_editor(&self) -> Option<Entity<CodeEditor>> {
        let split = self.split?;
        let index = self.tab_index(split.tab_id)?;
        Some(self.tabs.get(index)?.item.editor.clone())
    }

    /// 当前获得焦点的编辑器（跟随 focused_pane）。
    fn focused_editor(&self) -> Option<Entity<CodeEditor>> {
        match self.focused_pane {
            Pane::Split => self.split_editor().or_else(|| self.active_editor()),
            Pane::Main => self.active_editor(),
        }
    }

    /// 拆分 / 取消拆分 / 切换方向。
    ///
    /// 已分屏时：方向相同 → 取消拆分；方向不同 → 切成该方向。
    /// 这样 `Ctrl+\` 与 `Ctrl+Shift+\` 互为「左右 / 上下」，再按同键收起。
    ///
    /// 拆分时副 pane 默认显示主 pane 的下一个标签（只有一个标签则显示同一个，
    /// 便于对照编辑同一文件的不同位置）。
    fn toggle_split(&mut self, axis: SplitAxis, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        if let Some(split) = self.split {
            if split.axis == axis {
                // 同方向再按 = 收起
                self.split = None;
                self.focused_pane = Pane::Main;
                self.focus_active(window, cx);
                cx.notify();
                return;
            }
            // 换方向：保留两侧标签，只改布局
            if let Some(split) = self.split.as_mut() {
                split.axis = axis;
            }
            self.focus_focused_pane(window, cx);
            cx.notify();
            return;
        }
        let Some(current) = self.active_editor() else {
            return;
        };
        let len = self.tabs.len();
        let active = self.tabs.active_index();
        // 优先取「下一个」标签，没有下一个就用当前标签（同文件对照）
        let target_index = if len > 1 { (active + 1) % len } else { active };
        let Some(target) = self.tabs.get(target_index).map(|entry| entry.item.id) else {
            return;
        };
        self.split = Some(SplitPane {
            tab_id: target,
            ratio: 0.5,
            axis,
        });
        self.focused_pane = Pane::Split;
        let _ = current;
        // 焦点给副 pane，方便立刻在右侧编辑
        self.focus_focused_pane(window, cx);
        cx.notify();
    }

    /// 交换两个 pane 的内容（主 pane 的标签 ↔ 副 pane 的标签）。
    ///
    /// 实现上只需交换「副 pane 显示哪个 id」与「主 pane 的活动索引」，
    /// 因为编辑器实体本身不变，撤销栈 / 滚动位置都跟着走。
    fn swap_panes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(split) = self.split else {
            return;
        };
        let Some(main_id) = self.tabs.active_item().map(|tab| tab.id) else {
            return;
        };
        let Some(target_index) = self.tab_index(split.tab_id) else {
            return;
        };
        // 主 pane 切到原副 pane 的标签，副 pane 换成原主 pane 的标签
        self.tabs.activate(target_index);
        if let Some(split) = self.split.as_mut() {
            split.tab_id = main_id;
        }
        self.focus_focused_pane(window, cx);
        self.sync_window_title(window, cx);
        cx.notify();
    }

    /// 按当前 focused_pane 聚焦对应编辑器。
    fn focus_focused_pane(&self, window: &mut Window, cx: &App) {
        if let Some(editor) = self.focused_editor() {
            editor.read(cx).ensure_cursor_visible();
            editor.read(cx).focus(window);
        }
    }

    fn set_focused_pane(&mut self, pane: Pane, window: &mut Window, cx: &mut Context<Self>) {
        if pane == Pane::Split && self.split.is_none() {
            return;
        }
        self.focused_pane = pane;
        self.focus_focused_pane(window, cx);
        cx.notify();
    }
    fn activate_index(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.activate(index) {
            self.tab_scroll.scroll_to_item(index);
            self.focus_active(window, cx);
            self.sync_window_title(window, cx);
            cx.notify();
        }
    }

    fn activate_relative(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.activate_relative(delta) {
            self.tab_scroll.scroll_to_item(self.tabs.active_index());
            self.focus_active(window, cx);
            self.sync_window_title(window, cx);
            cx.notify();
        }
    }

    /// 拖拽排序的落点索引：根据 x 与各标签边界的相对位置计算。
    ///
    /// 没有任何已布局的标签信息时返回 None（首帧前 / 布局未知）。
    fn tab_drop_index(
        &self,
        dragged: usize,
        position: gpui::Point<Pixels>,
        cx: &Context<Self>,
    ) -> Option<usize> {
        let editor = self.active_editor()?;
        let bounds = editor.read(cx).content_bounds()?;
        let strip_x = f32::from(position.x);
        // 标签在编辑区上方的标签栏里，与编辑区共享横向范围；单个标签
        // 实际宽度不可得时退化为均分。
        let width = f32::from(bounds.size.width).max(1.0);
        let count = self.tabs.len();
        if count <= 1 {
            return None;
        }
        let left = f32::from(bounds.origin.x);
        let relative = (strip_x - left).clamp(0.0, width);
        let slot = ((relative / width) * count as f32).floor() as usize;
        let slot = slot.min(count - 1);
        (slot != dragged).then_some(slot)
    }

    fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.push_untitled(cx);
        self.focus_active(window, cx);
        self.sync_window_title(window, cx);
        cx.notify();
    }

    /// 按下标关闭标签（标签右键菜单用）：先取 id 再走统一的关闭链路。
    fn close_tab_at(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.tabs.get(index).map(|entry| entry.item.id) else {
            return;
        };
        if self.close_tab_by_id(id, cx).is_some() || self.tab_index(id).is_none() {
            self.focus_active(window, cx);
            self.sync_window_title(window, cx);
        }
        cx.notify();
    }

    /// 关闭标签；脏的未命名标签先走另存为。返回关闭后的活动编辑器。
    ///
    /// 不接触 `Window`：异步对话框回调里只能拿到 `AnyView`，焦点与标题由
    /// 调用方用窗口句柄处理。
    fn close_tab_by_id(&mut self, id: u64, cx: &mut Context<Self>) -> Option<Entity<CodeEditor>> {
        let index = self.tab_index(id)?;
        // 被关闭的标签若正显示在副 pane：先退出分屏，避免副 pane 指向已删除的标签
        if self.split.is_some_and(|split| split.tab_id == id) {
            self.split = None;
            self.focused_pane = Pane::Main;
        }
        if let Some(entry) = self.tabs.get_mut(index) {
            entry.item.autosave_task = None;
        }
        let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
        let (dirty, path, empty) = {
            let e = editor.read(cx);
            (
                e.is_dirty(),
                e.meta().path.clone(),
                e.text().trim().is_empty(),
            )
        };
        // 关闭前记下可重开的路径（存在才记；用于 Reopen Closed Editor）。
        let closed_path = path.clone().filter(|p| p.exists());
        if dirty && path.is_none() && !empty {
            // 未命名且非空：先另存为，成功后再关闭（取消则保留标签）
            self.start_save_as(id, true, cx);
            return None;
        }
        if let Some(path) = path.as_ref()
            && dirty
            && !path.exists()
        {
            // 路径已被外部删除且用户选择关闭：不写回（写回等于悄悄重建）
            self.record_closed(closed_path.clone());
            self.tabs.remove(index);
            storage::clear_recovery_doc(id);
            if self.tabs.is_empty() {
                self.push_untitled(cx);
            }
            cx.notify();
            return self.active_editor();
        }
        if let Some(path) = path
            && dirty
            && !self.write_editor(id, &editor, &path, cx)
        {
            return None; // 写盘失败不关闭，避免丢内容
        }
        self.record_closed(closed_path.clone());
        self.tabs.remove(index);
        // 内容已保存或用户明确关闭：这份标签的快照不再需要
        storage::clear_recovery_doc(id);
        if self.tabs.is_empty() {
            self.push_untitled(cx);
        }
        cx.notify();
        self.active_editor()
    }

    fn render_toasts(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if self.toasts.is_empty() {
            return None;
        }
        let theme = self.theme;
        let mut col = gpui::div().flex().flex_col().gap_2();
        for toast in &self.toasts {
            let color = match toast.kind {
                ToastKind::Success => theme.green,
                ToastKind::Error => theme.red,
            };
            col = col.child(
                gpui::div()
                    .px_3()
                    .py_2()
                    .rounded(px(nn_ui::theme::RADIUS_MENU))
                    .bg(rgb(theme.surface))
                    .border_1()
                    .border_color(rgb(theme.overlay))
                    .shadow_lg()
                    .max_w(px(380.))
                    .text_size(px(nn_ui::theme::FS_BODY))
                    .text_color(rgb(color))
                    .child(toast.text.clone()),
            );
        }
        Some(
            gpui::div()
                .absolute()
                .bottom(px(36.))
                .right(px(16.))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
                )
                .child(col)
                .into_any_element(),
        )
    }

    fn toast(&mut self, text: impl Into<String>, kind: ToastKind, cx: &mut Context<Self>) {
        let id = self.next_toast_id;
        self.next_toast_id += 1;
        self.toasts.push(ToastEntry {
            id,
            text: text.into(),
            kind,
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |root, cx| {
                root.toasts.retain(|t| t.id != id);
                cx.notify();
            });
        })
        .detach();
    }

    /// 打开文件并跳到指定行（1 起），用于 diff 行 Alt+点击等跨面板跳转。
    fn open_path_at_line(
        &mut self,
        path: PathBuf,
        line1: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.open_path(path, cx) {
            if let Some(editor) = self.active_editor() {
                editor.update(cx, |editor, cx| {
                    editor.restore_cursor(line1.saturating_sub(1), 0, cx)
                });
            }
            self.focus_active(window, cx);
            self.sync_window_title(window, cx);
        }
    }

    fn nav_current(&self, cx: &mut Context<Self>) -> Option<NavPos> {
        let tab = self.tabs.active_item()?;
        let id = tab.id;
        let offset = tab.editor.read(cx).cursor_offset();
        Some(NavPos { tab_id: id, offset })
    }

    /// 记录当前位置到返回栈（同一位置不重复记；新导航清空前进栈）。
    fn record_nav(&mut self, cx: &mut Context<Self>) {
        let Some(pos) = self.nav_current(cx) else {
            return;
        };
        let same = self
            .nav_back
            .last()
            .is_some_and(|p| p.tab_id == pos.tab_id && p.offset == pos.offset);
        if !same {
            self.nav_back.push(pos);
            let len = self.nav_back.len();
            if len > 100 {
                self.nav_back.drain(0..len - 100);
            }
        }
        self.nav_fwd.clear();
    }

    fn navigate_to_nav(&mut self, pos: NavPos, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.tab_index(pos.tab_id) {
            self.tabs.activate(index);
            if let Some(editor) = self.tabs.active_item().map(|tab| tab.editor.clone()) {
                editor.update(cx, |editor, cx| editor.set_cursor_offset(pos.offset, cx));
            }
            self.tab_scroll.scroll_to_item(self.tabs.active_index());
            self.focus_active(window, cx);
            self.sync_window_title(window, cx);
            cx.notify();
        }
    }

    fn on_nav_back(&mut self, _: &NavBack, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.nav_back.pop() else {
            return;
        };
        if let Some(cur) = self.nav_current(cx) {
            self.nav_fwd.push(cur);
        }
        self.navigate_to_nav(target, window, cx);
    }

    fn on_nav_forward(&mut self, _: &NavForward, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.nav_fwd.pop() else {
            return;
        };
        if let Some(cur) = self.nav_current(cx) {
            self.nav_back.push(cur);
        }
        self.navigate_to_nav(target, window, cx);
    }

    fn start_inbox_poll(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(300))
                    .await;
                let batches = single_instance::drain_inbox();
                if !batches.is_empty() {
                    let _ = this.update(cx, |root, cx| {
                        for batch in batches {
                            for path in batch {
                                root.open_path(path, cx);
                            }
                        }
                    });
                }
            }
        })
        .detach();
    }

    fn record_closed(&mut self, path: Option<PathBuf>) {
        if let Some(p) = path {
            self.closed_tabs.push(p);
            let len = self.closed_tabs.len();
            if len > 25 {
                self.closed_tabs.drain(0..len - 25);
            }
        }
    }

    /// 重新打开最近关闭的标签（跳过已被删除的路径）。
    fn reopen_closed_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(path) = self.closed_tabs.pop() {
            if path.exists() {
                self.open_path(path, cx);
                self.focus_active(window, cx);
                self.sync_window_title(window, cx);
                return;
            }
        }
    }

    fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.tabs.active_item().map(|tab| tab.id) else {
            return;
        };
        if let Some(editor) = self.close_tab_by_id(id, cx) {
            editor.read(cx).focus(window);
            self.sync_window_title(window, cx);
        }
    }

    fn focus_active(&self, window: &mut Window, cx: &App) {
        if let Some(editor) = self.active_editor() {
            // 切回的标签可能因窗口尺寸变化让光标落在视口外
            editor.read(cx).ensure_cursor_visible();
            editor.read(cx).focus(window);
        }
    }

    fn sync_window_title(&self, window: &mut Window, cx: &App) {
        let title = self.window_title(cx);
        window.set_window_title(&title);
    }

    fn window_title(&self, cx: &App) -> String {
        let title = match self.tabs.active() {
            Some(entry) => entry.item.title.clone().unwrap_or_else(|| {
                tab_title(entry.path.as_deref(), entry.item.editor.read(cx).is_dirty())
            }),
            None => "新文件".to_string(),
        };
        format!("NextNote · {title}")
    }

    // ---- 编辑事件 / 保存 ----

    fn on_editor_event(&mut self, tab_id: u64, event: &EditorEvent, cx: &mut Context<Self>) {
        match event {
            EditorEvent::Changed => {
                self.schedule_autosave(tab_id, cx);
                cx.notify(); // 标签栏的脏标记 / 标题
            }
            EditorEvent::Save => {
                self.save_tab(tab_id, cx);
                // Git 面板打开时，保存后刷新一次状态（工作区内容可能刚变化）。
                git_panel::refresh_if_open(self, cx);
            }
        }
    }

    /// 显式保存；未关联文件时打开「另存为」。
    fn save_tab(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(index) = self.tab_index(tab_id) else {
            return;
        };
        if let Some(entry) = self.tabs.get_mut(index) {
            entry.item.autosave_task = None;
        }
        let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
        match editor.read(cx).meta().path.clone() {
            Some(path) => {
                self.write_editor(tab_id, &editor, &path, cx);
            }
            None => {
                editor.update(cx, |editor, cx| {
                    editor.set_status("未关联文件：正在另存为…", cx)
                });
                self.start_save_as(tab_id, false, cx);
            }
        }
    }

    /// 原子写盘 + 清脏 + 清本标签快照；返回是否成功。
    fn write_editor(
        &mut self,
        tab_id: u64,
        editor: &Entity<CodeEditor>,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.settings.trim_trailing_whitespace_on_save {
            editor.update(cx, |editor, cx| {
                editor.trim_trailing_whitespace_all(cx);
            });
        }
        let bytes = editor.read(cx).bytes_for_save();
        match storage::save_atomic_bytes(path, &bytes) {
            Ok(()) => {
                tracing::info!(path = %path.display(), bytes = bytes.len(), "保存文件");
                watcher::note_self_write();
                storage::clear_recovery_doc(tab_id);
                if let Some(index) = self.tab_index(tab_id) {
                    self.tabs.get_mut(index).expect("刚校验过").item.stamp = FileStamp::read(path);
                }
                if !self.selftest {
                    let _ = storage::push_recent(path);
                }
                editor.update(cx, |editor, cx| {
                    editor.clear_dirty();
                    editor.set_status("已保存", cx);
                });
                cx.notify();
                true
            }
            Err(err) => {
                editor.update(cx, |editor, cx| {
                    editor.set_status(format!("保存失败：{err}"), cx)
                });
                self.toast(format!("保存失败：{err}"), ToastKind::Error, cx);
                false
            }
        }
    }

    /// 编辑后安排自动保存（防抖）；同时立刻写崩溃恢复快照。
    fn schedule_autosave(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(index) = self.tab_index(tab_id) else {
            return;
        };
        let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
        let (path, text, encoding, eol) = {
            let e = editor.read(cx);
            (
                e.meta().path.clone(),
                e.text(),
                e.encoding().id().to_string(),
                e.eol().id().to_string(),
            )
        };
        // 恢复快照同步写（保证非正常退出不丢内容；无路径文档也写）；
        // 同时记录编码 / 换行，恢复时不再依赖原文件是否还在
        let _ = storage::write_recovery_doc(
            tab_id,
            path.as_deref(),
            &text,
            Some(&encoding),
            Some(&eol),
        );
        if path.is_none() {
            if let Some(entry) = self.tabs.get_mut(index) {
                entry.item.autosave_task = None;
            }
            return; // 无路径文件不自动保存
        }
        let Some(delay) = self.autosave_delay else {
            // 自动保存被关闭：取消排队中的任务，只保留恢复快照
            if let Some(entry) = self.tabs.get_mut(index) {
                entry.item.autosave_task = None;
            }
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |root, cx| root.autosave_now(tab_id, cx))
                .ok();
        });
        if let Some(entry) = self.tabs.get_mut(index) {
            entry.item.autosave_task = Some(task);
        }
    }

    /// 防抖到点：若已脏则原子写。
    fn autosave_now(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(index) = self.tab_index(tab_id) else {
            return;
        };
        if let Some(entry) = self.tabs.get_mut(index) {
            entry.item.autosave_task = None;
        }
        // 外部修改冲突未决：暂停自动保存，等用户选择重新加载 / 保留本地
        if self
            .conflicts
            .iter()
            .any(|conflict| conflict.tab_id == tab_id)
        {
            return;
        }
        let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
        let (dirty, path) = {
            let e = editor.read(cx);
            (e.is_dirty(), e.meta().path.clone())
        };
        // 重新读路径：等待期间可能「另存为」换了目标文件，不能写回旧路径
        let Some(path) = path else {
            return;
        };
        if !dirty {
            return;
        }
        if self.settings.trim_trailing_whitespace_on_save {
            editor.update(cx, |editor, cx| {
                editor.trim_trailing_whitespace_all(cx);
            });
        }
        let bytes = editor.read(cx).bytes_for_save();
        match storage::save_atomic_bytes(&path, &bytes) {
            Ok(()) => {
                watcher::note_self_write();
                storage::clear_recovery_doc(tab_id);
                if let Some(index) = self.tab_index(tab_id) {
                    self.tabs.get_mut(index).expect("刚校验过").item.stamp = FileStamp::read(&path);
                }
                editor.update(cx, |editor, cx| {
                    editor.clear_dirty();
                    editor.set_status("已自动保存", cx);
                });
                cx.notify();
            }
            Err(err) => editor.update(cx, |editor, cx| {
                editor.set_status(format!("自动保存失败：{err}"), cx)
            }),
        }
    }

    // ---- 文件对话框 ----

    /// 打开平台文件选择器，选中的路径各开一个标签（已打开的去重聚焦）。
    fn prompt_open(&mut self, cx: &mut Context<Self>) {
        if self.open_dialog_active {
            return;
        }
        self.open_dialog_active = true;
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("打开".into()),
        });
        let window = self.window;
        cx.spawn(async move |this, cx| {
            let (paths, error) = match receiver.await {
                Ok(Ok(Some(paths))) => (paths, None),
                Ok(Ok(None)) => (Vec::new(), None),
                Ok(Err(err)) => (Vec::new(), Some(format!("文件选择器不可用：{err}"))),
                Err(_) => (Vec::new(), None),
            };
            let outcome = this
                .update(cx, |root, cx| {
                    root.open_dialog_active = false;
                    if let Some(error) = error
                        && let Some(editor) = root.active_editor()
                    {
                        editor.update(cx, |editor, cx| editor.set_status(error.clone(), cx));
                    }
                    for path in paths {
                        root.open_path(path, cx);
                    }
                    cx.notify();
                    root.active_editor()
                        .map(|editor| (editor, root.window_title(cx)))
                })
                .ok()
                .flatten();
            if let (Some(handle), Some((editor, title))) = (window, outcome) {
                let _ = handle.update(cx, |_, window, cx| {
                    editor.read(cx).focus(window);
                    window.set_window_title(&title);
                });
            }
        })
        .detach();
    }

    /// 另存为：成功后关联路径并写盘；`close_after` 用于关闭脏的未命名标签。
    fn start_save_as(&mut self, tab_id: u64, close_after: bool, cx: &mut Context<Self>) {
        if self.save_as.is_some() {
            return;
        }
        let Some(index) = self.tab_index(tab_id) else {
            return;
        };
        let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
        let current = editor.read(cx).meta().path.clone();
        let dir = current
            .as_ref()
            .and_then(|path| path.parent())
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let suggested = current
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "未命名.txt".to_string());
        let receiver = cx.prompt_for_new_path(&dir, Some(&suggested));
        let window = self.window;
        self.save_as = Some(PendingSaveAs {
            tab_id,
            close_after,
        });
        cx.spawn(async move |this, cx| {
            let (path, error) = match receiver.await {
                Ok(Ok(path)) => (path, None),
                Ok(Err(err)) => (None, Some(format!("另存为不可用：{err}"))),
                Err(_) => (None, None),
            };
            let outcome = this
                .update(cx, |root, cx| {
                    let close = root.finish_save_as(tab_id, path, error, cx);
                    close.then(|| {
                        let editor = root.close_tab_by_id(tab_id, cx);
                        editor.map(|editor| (editor, root.window_title(cx)))
                    })
                })
                .ok()
                .flatten()
                .flatten();
            if let (Some(handle), Some((editor, title))) = (window, outcome) {
                let _ = handle.update(cx, |_, window, cx| {
                    editor.read(cx).focus(window);
                    window.set_window_title(&title);
                });
            }
        })
        .detach();
    }

    /// 另存为结果落地；返回是否需要在关闭逻辑里继续关掉该标签。
    fn finish_save_as(
        &mut self,
        tab_id: u64,
        path: Option<PathBuf>,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self
            .save_as
            .as_ref()
            .is_some_and(|pending| pending.tab_id == tab_id)
        {
            return false;
        }
        let pending = self.save_as.take().expect("刚校验过");
        if let Some(error) = error {
            if let Some(index) = self.tab_index(tab_id) {
                let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
                editor.update(cx, |editor, cx| editor.set_status(error, cx));
            }
            return false;
        }
        let Some(path) = path else {
            return false; // 用户取消
        };
        let Some(index) = self.tab_index(tab_id) else {
            return false;
        };
        let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
        editor.update(cx, |editor, cx| editor.set_path(path.clone(), cx));
        if let Some(entry) = self.tabs.get_mut(index) {
            entry.path = Some(path.clone());
        }
        let saved = self.write_editor(tab_id, &editor, &path, cx);
        cx.notify();
        saved && pending.close_after
    }

    // ---- 设置面板 ----

    /// 保存活动标签（全局 `Ctrl+S`：焦点不在编辑器里时也能保存）。
    /// 「文件 → 导出为 HTML…」：把活动标签导出到同目录 `<name>.html`（原子写）。
    fn export_active_html(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.active_editor() else {
            return;
        };
        let (text, token, path) = {
            let e = editor.read(cx);
            (e.text(), e.meta().language.token, e.meta().path.clone())
        };
        let Some(path) = path else {
            editor.update(cx, |editor, cx| {
                editor.set_status("未命名文档无法导出：请先保存", cx)
            });
            return;
        };
        let html = nn_ui::export_html::export_html(&text, token, self.theme, true);
        // 源文件本身是 .html 时避免覆盖：追加 .export.html。
        let target = if path.extension().and_then(|e| e.to_str()) == Some("html") {
            path.with_file_name(format!(
                "{}.export.html",
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("export")
            ))
        } else {
            path.with_extension("html")
        };
        let result = storage::save_atomic_bytes(&target, html.as_bytes());
        let message = match result {
            Ok(()) => {
                tracing::info!(path = %target.display(), bytes = html.len(), "导出 HTML");
                format!("已导出：{}", target.display())
            }
            Err(err) => {
                tracing::warn!(path = %target.display(), error = %err, "导出 HTML 失败");
                format!("导出失败：{err}")
            }
        };
        editor.update(cx, |editor, cx| editor.set_status(message, cx));
    }

    fn save_active(&mut self, cx: &mut Context<Self>) {
        // 分屏时保存焦点所在 pane 的标签；单 pane 即活动标签
        let id = match self.focused_pane {
            Pane::Split => self.split.map(|split| split.tab_id),
            Pane::Main => None,
        }
        .or_else(|| self.tabs.active_item().map(|tab| tab.id));
        if let Some(id) = id {
            self.save_tab(id, cx);
        }
    }

    fn on_save_all(&mut self, _: &SaveAll, _: &mut Window, cx: &mut Context<Self>) {
        self.save_all(cx);
    }

    fn on_reopen_closed_tab(
        &mut self,
        _: &ReopenClosedTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reopen_closed_tab(window, cx);
    }

    /// 全部保存：有路径的脏标签逐个落盘；遇到未命名脏标签则触发其另存为并返回。
    fn save_all(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<u64> = self.tabs.iter().map(|entry| entry.item.id).collect();
        let mut saved = 0usize;
        let mut first_unnamed_dirty: Option<u64> = None;
        for id in ids {
            let Some(index) = self.tab_index(id) else {
                continue;
            };
            let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
            let (dirty, path) = {
                let e = editor.read(cx);
                (e.is_dirty(), e.meta().path.clone())
            };
            if !dirty {
                continue;
            }
            match path {
                Some(path) => {
                    if self.write_editor(id, &editor, &path, cx) {
                        saved += 1;
                    }
                }
                None => {
                    if first_unnamed_dirty.is_none() {
                        first_unnamed_dirty = Some(id);
                    }
                }
            }
        }
        if let Some(id) = first_unnamed_dirty {
            if let Some(index) = self.tab_index(id) {
                let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
                editor.update(cx, |e, cx| {
                    e.set_status("全部保存：请先为未命名文档另存为…", cx)
                });
            }
            self.save_tab(id, cx);
            return;
        }
        if saved > 0
            && let Some(editor) = self.active_editor()
        {
            editor.update(cx, |e, cx| {
                e.set_status(format!("已保存 {saved} 个文件"), cx)
            });
        }
        if saved > 0 {
            self.toast(format!("已保存 {saved} 个文件"), ToastKind::Success, cx);
        }
        cx.notify();
    }

    /// 切换活动标签保存时使用的换行符（内存始终 LF）。
    fn set_active_eol(&mut self, eol: LineEnding, cx: &mut Context<Self>) {
        if let Some(editor) = self.active_editor() {
            editor.update(cx, |editor, cx| {
                editor.set_eol(eol, cx);
                editor.set_status(format!("换行符：{}", eol.id().to_uppercase()), cx);
            });
            cx.notify();
        }
    }

    /// 字号缩放（菜单 / `Ctrl+=` / `Ctrl+-`），按比例带动行高。
    fn zoom(&mut self, delta: f32, cx: &mut Context<Self>) {
        let old = self.settings.font_size;
        let new = (old + delta).clamp(8.0, 48.0);
        if (new - old).abs() > f32::EPSILON {
            self.settings.font_size = new;
            self.settings.line_height = (self.settings.line_height * new / old.max(1.0))
                .round()
                .clamp(new + 2.0, 64.0);
            self.apply_settings(cx);
        }
    }

    fn toggle_menu(&mut self, kind: menu_bar::MenuKind, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        self.open_menu = if self.open_menu == Some(kind) {
            None
        } else {
            Some(kind)
        };
        cx.notify();
    }

    fn toggle_line_numbers(&mut self, cx: &mut Context<Self>) {
        self.settings.show_line_numbers = !self.settings.show_line_numbers;
        self.apply_settings(cx);
    }

    fn set_theme_mode(&mut self, mode: &str, cx: &mut Context<Self>) {
        self.settings.theme_mode = mode.to_string();
        self.apply_settings(cx);
    }

    /// 退出：保存所有有路径的脏标签 → 存会话 → 退出。
    /// 未命名标签的内容已在恢复快照里，下次启动会提示恢复。
    fn quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<u64> = self.tabs.iter().map(|entry| entry.item.id).collect();
        for id in ids {
            let Some(index) = self.tab_index(id) else {
                continue;
            };
            let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
            let (path, dirty) = {
                let e = editor.read(cx);
                (e.meta().path.clone(), e.is_dirty())
            };
            if let Some(path) = path
                && dirty
            {
                self.write_editor(id, &editor, &path, cx);
            }
        }
        let (width, height) = match window.window_bounds() {
            WindowBounds::Windowed(bounds) => (
                Some(f32::from(bounds.size.width)),
                Some(f32::from(bounds.size.height)),
            ),
            _ => (None, None),
        };
        self.save_session(width, height, cx);
        cx.quit();
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.recovery.is_some() {
            return; // 恢复提示优先，先决定恢复/丢弃
        }
        self.open_menu = None;
        self.quick_open = None;
        self.encoding_picker = None;
        self.settings_open = true;
        window.focus(&self.modal_focus.clone());
        cx.notify();
    }

    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_open {
            return;
        }
        self.settings_open = false;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// 关闭设置面板并用编辑器打开 settings.json 手编（内存 Settings 不回灌，
    /// 下次启动或再次进入设置面板时按其内容重载）。
    fn open_settings_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = Settings::path();
        if !path.exists() {
            // 尚未保存过设置：先落一份当前值，保证随后能打开到有效文件。
            let _ = self.settings.save();
        }
        self.close_settings(window, cx);
        self.open_path(path, cx);
    }

    /// 把 `Settings` 应用到所有标签并落盘（设置面板每次改动后调用）。
    fn apply_settings(&mut self, cx: &mut Context<Self>) {
        self.settings.sanitize();
        i18n::set_lang(i18n::Lang::from_id(&self.settings.language));
        let appearance = cx.window_appearance();
        let mode = nn_ui::theme::ThemeMode::from_name(&self.settings.theme_mode);
        self.theme = nn_ui::theme::theme_for_ids(
            &self.settings.theme_id_dark,
            &self.settings.theme_id_light,
            mode,
            appearance,
        );
        self.prefs = editor_prefs(&self.settings);
        self.show_line_numbers = self.settings.show_line_numbers;
        self.autosave_delay = self.settings.autosave_delay();
        if self.autosave_delay.is_none() {
            // 关闭自动保存后，排队中的任务不再触发（恢复快照仍在写）
            for entry in self.tabs.iter_mut() {
                entry.item.autosave_task = None;
            }
        }
        let prefs = self.prefs.clone();
        let theme = self.theme;
        let show_line_numbers = self.show_line_numbers;
        for entry in self.tabs.iter() {
            entry.item.editor.update(cx, |editor, cx| {
                editor.set_prefs(prefs.clone(), cx);
                editor.set_show_line_numbers(show_line_numbers, cx);
                editor.set_theme(theme, cx);
            });
        }
        // 设置里切换主题同样要同步 Git 面板的提交框 / 过滤框等输入组件。
        git_panel::apply_theme(self, theme, cx);
        if let Some(prompt) = &self.git_prompt {
            prompt
                .input
                .update(cx, |input, cx| input.set_theme(theme, cx));
        }
        if self.settings.save().is_err()
            && let Some(editor) = self.active_editor()
        {
            editor.update(cx, |editor, cx| {
                editor.set_status("设置保存失败：请检查配置目录权限", cx)
            });
        }
        cx.notify();
    }

    /// 注册窗口外观（系统亮/暗）监听：`跟随系统` 模式下，运行中切换系统主题时
    /// 即时重算主题并同步到所有标签的编辑器，无需重启或改动设置。
    fn observe_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sub = cx.observe_window_appearance(window, |root, window, cx| {
            let mode = nn_ui::theme::ThemeMode::from_name(&root.settings.theme_mode);
            let theme = nn_ui::theme::theme_for_ids(
                &root.settings.theme_id_dark,
                &root.settings.theme_id_light,
                mode,
                window.appearance(),
            );
            // 显式亮/暗模式下 theme 不随外观变化，相等则跳过以免无谓重绘。
            if theme != root.theme {
                root.set_theme_everywhere(theme, cx);
            }
        });
        self.appearance_sub = Some(sub);
    }

    /// 把主题同步到所有标签的编辑器（含分屏另一侧），并触发重绘。
    fn set_theme_everywhere(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        for entry in self.tabs.iter() {
            entry.item.editor.update(cx, |editor, cx| {
                editor.set_theme(theme, cx);
            });
        }
        // Git 面板内的提交框 / 过滤框等输入组件也需要跟随主题，否则会保留旧（浅色）底色。
        git_panel::apply_theme(self, theme, cx);
        if let Some(prompt) = &self.git_prompt {
            prompt
                .input
                .update(cx, |input, cx| input.set_theme(theme, cx));
        }
        cx.notify();
    }

    // ---- 外部修改检测 ----

    /// 扫描所有有路径的标签：干净文档自动重载，脏文档排队等用户选择。
    ///
    /// `refresh_tree` 为真时同时清空侧栏目录缓存（文件系统事件 / 周期兜底）。
    fn check_external_changes(&mut self, refresh_tree: bool, cx: &mut Context<Self>) {
        let paths: Vec<PathBuf> = self
            .tabs
            .iter()
            .filter_map(|entry| entry.item.editor.read(cx).meta().path.clone())
            .collect();
        let mut dirs = if self.sidebar_open {
            self.sidebar.expanded_dirs()
        } else {
            Vec::new()
        };
        if git_panel::is_visible(self) {
            dirs.extend(git_panel::watch_dirs(self));
        }
        watcher::retarget_watches(&paths, &dirs);

        if refresh_tree && git_panel::is_visible(self) {
            // 外部 git 操作（终端 commit / 切分支 / stash）后自动刷新面板。
            git_panel::refresh(self, cx);
        }
        if refresh_tree && self.sidebar_open {
            self.sidebar.refresh();
            cx.notify();
        }
        if self.tabs.is_empty() {
            return;
        }

        let ids: Vec<u64> = self.tabs.iter().map(|entry| entry.item.id).collect();
        let mut changed = false;
        for id in ids {
            let Some(index) = self.tab_index(id) else {
                continue;
            };
            let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
            let (path, dirty, stamp) = {
                let e = editor.read(cx);
                (
                    e.meta().path.clone(),
                    e.is_dirty(),
                    self.tabs.get(index).expect("刚校验过").item.stamp,
                )
            };
            let Some(path) = path else {
                continue;
            };
            // 文件被外部删除：标签内容仍在内存，交给用户决定
            let deleted = !path.exists();
            if deleted {
                if !self.conflicts.iter().any(|conflict| conflict.tab_id == id) {
                    if let Some(entry) = self.tabs.get_mut(index) {
                        entry.item.autosave_task = None; // 防止自动保存悄悄重建文件
                    }
                    tracing::warn!(path = %path.display(), "文件被外部删除，进入冲突面板");
                    self.conflicts.push(FileConflict {
                        tab_id: id,
                        path,
                        deleted: true,
                    });
                    changed = true;
                }
                continue;
            }
            let Some(disk) = FileStamp::read(&path) else {
                continue;
            };
            let Some(stamp) = stamp else {
                // 首次建立基线（例如自测里直接改了 meta.path）
                if let Some(entry) = self.tabs.get_mut(index) {
                    entry.item.stamp = Some(disk);
                }
                continue;
            };
            if stamp.same(disk) {
                continue;
            }
            if !dirty {
                if self.reload_tab_from_disk(id, cx) {
                    tracing::info!(path = %path.display(), "外部修改，已自动重新加载");
                    changed = true;
                }
            } else if !self.conflicts.iter().any(|conflict| conflict.tab_id == id) {
                tracing::warn!(path = %path.display(), "外部修改且本地有改动，进入冲突面板");
                // 未决定前暂停该标签的自动保存，避免直接覆盖外部修改
                if let Some(entry) = self.tabs.get_mut(index) {
                    entry.item.autosave_task = None;
                }
                self.conflicts.push(FileConflict {
                    tab_id: id,
                    path,
                    deleted: false,
                });
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    /// 从磁盘重新加载标签内容（丢弃本地未保存修改，光标 / 滚动尽量保留）。
    fn reload_tab_from_disk(&mut self, tab_id: u64, cx: &mut Context<Self>) -> bool {
        let Some(index) = self.tab_index(tab_id) else {
            return false;
        };
        let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
        let Some(path) = editor.read(cx).meta().path.clone() else {
            return false;
        };
        let (line, col) = editor.read(cx).line_col();
        let scroll_line = editor.read(cx).scroll_line();
        match load_path(&path) {
            Ok(LoadedFile { doc, meta, warning }) => {
                editor.update(cx, |editor, cx| {
                    editor.reload(doc, meta, cx);
                    editor.restore_cursor(line.saturating_sub(1), col.saturating_sub(1), cx);
                    editor.set_scroll_line(scroll_line, cx);
                    match warning {
                        Some(warning) => editor.set_status(warning, cx),
                        None => editor.set_status("已重新加载外部修改", cx),
                    }
                });
                storage::clear_recovery_doc(tab_id);
                if let Some(entry) = self.tabs.get_mut(index) {
                    entry.path = Some(path.clone());
                    entry.item.stamp = FileStamp::read(&path);
                }
                self.conflicts.retain(|conflict| conflict.tab_id != tab_id);
                true
            }
            Err(err) => {
                editor.update(cx, |editor, cx| {
                    editor.set_status(format!("重新加载失败：{err}"), cx)
                });
                // 失败也更新基线，避免每轮轮询都重复提示
                if let Some(entry) = self.tabs.get_mut(index) {
                    entry.item.stamp = FileStamp::read(&path);
                }
                false
            }
        }
    }

    /// 从磁盘重新加载当前标签（手动「重新加载」）；有未保存修改时拒绝以免丢失。
    pub(crate) fn revert_active_from_disk(&mut self, cx: &mut Context<Self>) {
        let Some(tab_id) = self.tabs.active_item().map(|tab| tab.id) else {
            return;
        };
        if let Some(editor) = self.active_editor()
            && editor.read(cx).is_dirty()
        {
            editor.update(cx, |editor, cx| {
                editor.set_status("有未保存修改：请先保存或撤销，再重新加载", cx)
            });
            return;
        }
        self.reload_tab_from_disk(tab_id, cx);
    }

    fn resolve_conflict(&mut self, tab_id: u64, action: ConflictAction, cx: &mut Context<Self>) {
        match action {
            ConflictAction::Reload => {
                self.reload_tab_from_disk(tab_id, cx);
            }
            ConflictAction::KeepLocal => {
                let Some(index) = self.tab_index(tab_id) else {
                    self.conflicts.retain(|conflict| conflict.tab_id != tab_id);
                    return;
                };
                let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
                let path = editor.read(cx).meta().path.clone();
                if let Some(path) = path
                    && let Some(entry) = self.tabs.get_mut(index)
                {
                    entry.item.stamp = FileStamp::read(&path);
                }
                self.conflicts.retain(|conflict| conflict.tab_id != tab_id);
                editor.update(cx, |editor, cx| {
                    editor.set_status("已保留本地修改（下次保存会覆盖磁盘内容）", cx)
                });
            }
            // 文件被外部删除：选择「保存回磁盘」会重新写回原路径
            ConflictAction::Recreate => {
                let Some(index) = self.tab_index(tab_id) else {
                    self.conflicts.retain(|conflict| conflict.tab_id != tab_id);
                    return;
                };
                let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
                let path = editor.read(cx).meta().path.clone();
                let Some(path) = path else {
                    self.conflicts.retain(|conflict| conflict.tab_id != tab_id);
                    return;
                };
                if self.write_editor(tab_id, &editor, &path, cx) {
                    self.conflicts.retain(|conflict| conflict.tab_id != tab_id);
                }
            }
            // 文件被外部删除：关闭标签（内容已在内存，关闭即丢弃）
            ConflictAction::Drop => {
                self.conflicts.retain(|conflict| conflict.tab_id != tab_id);
                self.close_tab_by_id(tab_id, cx);
            }
        }
        cx.notify();
    }

    fn resolve_all_conflicts(&mut self, action: ConflictAction, cx: &mut Context<Self>) {
        let ids: Vec<u64> = self
            .conflicts
            .iter()
            .map(|conflict| conflict.tab_id)
            .collect();
        for id in ids {
            self.resolve_conflict(id, action, cx);
        }
    }

    fn conflict_count(&self) -> usize {
        self.conflicts.len()
    }

    /// 冲突提示：浮动面板，不抢焦点（用户可以先继续输入）。
    fn render_conflict_panel(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if self.conflicts.is_empty() || self.recovery.is_some() || self.settings_open {
            return None;
        }
        let theme = self.theme;
        let mut card = gpui::div()
            .id("conflict-panel")
            .absolute()
            .left(px(16.))
            .bottom(px(30.))
            .w(px(460.))
            .p_3()
            .rounded(px(8.))
            .bg(rgb(theme.surface))
            .border_1()
            .border_color(rgb(theme.overlay))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_2()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
            )
            .child(
                gpui::div()
                    .text_size(px(13.))
                    .text_color(rgb(theme.fg))
                    .child("检测到外部修改"),
            )
            .child(
                gpui::div()
                    .text_size(px(11.))
                    .text_color(rgb(theme.muted))
                    .child(concat!(
                        "磁盘文件已被其他程序修改。重新加载会丢弃本地修改；",
                        "保留本地则之后的保存（含自动保存）会覆盖磁盘文件。"
                    )),
            );

        let has_deleted = self.conflicts.iter().any(|conflict| conflict.deleted);

        if has_deleted {
            card = card.child(
                gpui::div()
                    .text_size(px(11.))
                    .text_color(rgb(theme.red))
                    .child(concat!(
                        "「保存回磁盘」把标签内容重新写回原路径；",
                        "「关闭标签」丢弃内存中的内容。"
                    )),
            );
        }

        for (index, conflict) in self.conflicts.iter().take(4).enumerate() {
            let name = conflict
                .path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "未命名".to_string());
            let name = if conflict.deleted {
                format!("{name}（已删除）")
            } else {
                name
            };
            let tab_id = conflict.tab_id;
            let deleted = conflict.deleted;
            card = card.child(
                gpui::div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        gpui::div()
                            .flex_1()
                            .text_size(px(12.))
                            .text_color(rgb(if deleted { theme.red } else { theme.fg }))
                            .child(name),
                    )
                    .when(deleted, |row| {
                        row.child(
                            panel_button(theme, "保存回磁盘", true)
                                .id(("conflict-recreate", index))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                                        root.resolve_conflict(tab_id, ConflictAction::Recreate, cx)
                                    }),
                                ),
                        )
                        .child(
                            panel_button(theme, "关闭标签", false)
                                .id(("conflict-drop", index))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                                        root.resolve_conflict(tab_id, ConflictAction::Drop, cx)
                                    }),
                                ),
                        )
                    })
                    .when(!deleted, |row| {
                        row.child(
                            panel_button(theme, "重新加载", false)
                                .id(("conflict-reload", index))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                                        root.resolve_conflict(tab_id, ConflictAction::Reload, cx)
                                    }),
                                ),
                        )
                        .child(
                            panel_button(theme, "保留本地", true)
                                .id(("conflict-keep", index))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                                        root.resolve_conflict(tab_id, ConflictAction::KeepLocal, cx)
                                    }),
                                ),
                        )
                    }),
            );
        }
        let more = self.conflicts.len().saturating_sub(4);
        if more > 0 {
            card = card.child(
                gpui::div()
                    .text_size(px(11.))
                    .text_color(rgb(theme.muted))
                    .child(format!("…另有 {more} 个文件")),
            );
        }
        card = card.child(
            gpui::div()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    panel_button(theme, "全部重新加载", false)
                        .id("conflict-reload-all")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                                root.resolve_all_conflicts(ConflictAction::Reload, cx)
                            }),
                        ),
                )
                .when(has_deleted, |card| {
                    card.child(
                        panel_button(theme, "已删文件全部保存", false)
                            .id("conflict-recreate-all")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|root, _: &MouseDownEvent, _, cx| {
                                    root.resolve_all_conflicts(ConflictAction::Recreate, cx)
                                }),
                            ),
                    )
                })
                .child(
                    panel_button(theme, "全部保留", true)
                        .id("conflict-keep-all")
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                                root.resolve_all_conflicts(ConflictAction::KeepLocal, cx)
                            }),
                        ),
                ),
        );
        Some(card.into_any_element())
    }

    // ---- 崩溃恢复 ----

    /// 恢复全部快照：已打开的同路径标签直接替换内容，其余新建标签。
    fn restore_all_recovery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.recovery.take() else {
            return;
        };
        let count = prompt.docs.len();
        // 列表新的在前；按旧→新打开，最“新”的那份成为活动标签
        for doc in prompt.docs.into_iter().rev() {
            self.restore_recovery_doc(doc, cx);
        }
        storage::clear_all_recovery();
        self.focus_active(window, cx);
        self.sync_window_title(window, cx);
        cx.notify();
        if let Some(editor) = self.active_editor() {
            editor.update(cx, |editor, cx| {
                editor.set_status(format!("已从恢复快照打开 {count} 个标签"), cx)
            });
        }
    }

    /// 丢弃全部快照（磁盘上的文件保持原样）。
    fn discard_recovery(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.recovery.take().is_none() {
            return;
        }
        storage::clear_all_recovery();
        self.focus_active(window, cx);
        self.sync_window_title(window, cx);
        cx.notify();
    }

    fn restore_recovery_doc(&mut self, doc: RecoveryDoc, cx: &mut Context<Self>) {
        // 会话里已经打开了同一个文件：用快照内容替换，避免出现两个同路径标签
        if let Some(path) = doc.path.clone()
            && let Some(index) = self.tabs.find_path(&path)
        {
            let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
            editor.update(cx, |editor, cx| editor.restore_text(&doc.content, cx));
            self.tabs.activate(index);
            return;
        }
        let loaded = recovered_loaded(&doc);
        let tab = self.make_tab(loaded, cx);
        tab.editor.update(cx, |editor, cx| editor.mark_dirty(cx));
        let path = doc.path.clone();
        self.tabs.push(path, tab);
    }

    // ---- 会话 ----

    /// 关窗前同步保存会话（标签、光标、滚动位置、窗口几何）。
    /// 最大化 / 全屏时不保存几何（下次仍按普通窗口尺寸打开）。
    fn save_session(&self, width: Option<f32>, height: Option<f32>, cx: &mut Context<Self>) {
        if self.selftest {
            return; // 自测不覆盖用户会话
        }
        let views: Vec<nextnote::storage::TabView> = self
            .tabs
            .iter()
            .map(|entry| {
                let e = entry.item.editor.read(cx);
                let (line, col) = e.line_col(); // 1 起 → 存 0 起
                (
                    e.meta().path.clone(),
                    (
                        line.saturating_sub(1),
                        col.saturating_sub(1),
                        e.scroll_line(),
                    ),
                )
            })
            .collect();
        let pinned: Vec<bool> = self.tabs.iter().map(|entry| entry.pinned).collect();
        let bookmarks: Vec<(Option<PathBuf>, Vec<usize>)> = self
            .tabs
            .iter()
            .map(|entry| {
                let e = entry.item.editor.read(cx);
                (e.meta().path.clone(), e.bookmark_lines().to_vec())
            })
            .collect();
        let mut session = SessionState::from_open_tabs(&views, self.tabs.active_index(), &pinned);
        // 把书签按路径回填到对应标签快照（未命名标签不落会话）。
        for (path, lines) in bookmarks {
            if let Some(path) = path
                && let Some(tab) = session.tabs.iter_mut().find(|tab| tab.path == path)
            {
                tab.bookmarks = lines;
            }
        }
        session.sidebar_open = self.sidebar_open;
        session.sidebar_width = Some(self.sidebar.width());
        session.git_panel_open = self.sidebar_pane == SidebarPane::Git;
        let workspace_root = self.sidebar.root().map(|path| path.to_path_buf());
        session.workspace_closed = workspace_root.is_none();
        session.workspace_root = workspace_root;
        session.window = width
            .zip(height)
            .map(|(width, height)| nextnote::storage::WindowState {
                width,
                height,
                x: None,
                y: None,
            });
        let _ = storage::save_session(&session);
    }

    // ---- 标签栏 ----

    /// 副 pane 的标签栏：分屏时贴在副 pane 顶部，显示该 pane 的标签。
    ///
    /// 副 pane 只显示一个标签，所以不需要横向滚动与侧栏按钮；
    /// 高度与主标签栏一致（32px），保证两半编辑区顶部对齐。
    /// 点击标签把它与主 pane 互换（让它在主 pane 继续编辑）。
    fn render_split_tab_strip(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let split = self.split?;
        let index = self.tab_index(split.tab_id)?;
        let theme = self.theme;
        let focused = self.focused_pane == Pane::Split;
        let entry = self.tabs.get(index)?;
        let dirty = entry.item.editor.read(cx).is_dirty();
        let pinned = entry.pinned;
        let title =
            entry.item.title.clone().unwrap_or_else(|| {
                tab_title(entry.item.editor.read(cx).meta().path.as_deref(), dirty)
            });
        let tab_id = entry.item.id;

        Some(
            gpui::div()
                .flex()
                .items_center()
                .h(px(32.))
                .flex_none()
                .bg(rgb(theme.surface))
                .border_b_1()
                .border_color(rgb(theme.overlay))
                .overflow_hidden()
                // 左侧细条：焦点在副 pane 时亮起，与主 pane 的顶部强调条呼应
                .child(
                    gpui::div()
                        .w(px(2.))
                        .h_full()
                        .flex_none()
                        .bg(rgb(if focused { theme.blue } else { theme.surface })),
                )
                .child(
                    gpui::div()
                        .id("split-tab")
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_3()
                        .h_full()
                        .flex_shrink_0()
                        .bg(rgb(theme.body_bg))
                        .text_size(px(12.))
                        .text_color(rgb(theme.fg))
                        .cursor(CursorStyle::PointingHand)
                        // 点击标签：与主 pane 互换（等价于「在主 pane 打开它」）
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|root, _: &MouseDownEvent, window, cx| {
                                root.swap_panes(window, cx);
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Middle,
                            cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                if let Some(editor) = root.close_tab_by_id(tab_id, cx) {
                                    editor.read(cx).focus(window);
                                    root.sync_window_title(window, cx);
                                }
                            }),
                        )
                        .when(pinned, |tab| {
                            tab.child(
                                gpui::div()
                                    .flex_none()
                                    .text_size(px(10.))
                                    .text_color(rgb(theme.muted))
                                    .child("📌"),
                            )
                        })
                        .child(gpui::div().size(px(6.)).rounded(px(3.)).bg(if dirty {
                            rgb(theme.blue).into()
                        } else {
                            gpui::transparent_black()
                        }))
                        .child(
                            gpui::div()
                                .max_w(px(200.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(title),
                        )
                        .child(
                            gpui::div()
                                .id("split-tab-close")
                                .ml_1()
                                .px_1()
                                .text_color(rgb(theme.muted))
                                .cursor(CursorStyle::PointingHand)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        if let Some(editor) = root.close_tab_by_id(tab_id, cx) {
                                            editor.read(cx).focus(window);
                                            root.sync_window_title(window, cx);
                                        }
                                    }),
                                )
                                .child("×"),
                        ),
                )
                // 右侧留白：撑满标签条，避免点击空白处落到编辑器上
                .child(gpui::div().flex_1())
                .into_any_element(),
        )
    }
    /// 侧栏开关按钮（≡）——标签栏左端的固定元素。
    fn sidebar_toggle_button(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let theme = self.theme;
        gpui::div()
            .id("tab-sidebar-toggle")
            .px_2()
            .h_full()
            .flex()
            .items_center()
            .flex_shrink_0()
            .border_r_1()
            .border_color(rgb(theme.overlay))
            .text_size(px(13.))
            .text_color(rgb(if self.sidebar_open {
                theme.fg
            } else {
                theme.muted
            }))
            .cursor(CursorStyle::PointingHand)
            .hover(|style| style.bg(rgb(theme.body_bg)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    root.toggle_sidebar(window, cx);
                }),
            )
            .child("≡")
    }

    /// 新建标签按钮（+）——标签栏右端的固定元素。
    fn new_tab_button(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let theme = self.theme;
        gpui::div()
            .id("tab-new")
            .px_3()
            .h_full()
            .flex()
            .items_center()
            .flex_shrink_0()
            .text_size(px(14.))
            .text_color(rgb(theme.muted))
            .cursor(CursorStyle::PointingHand)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    root.new_tab(window, cx);
                }),
            )
            .child("+")
    }

    /// 副 pane 的标签（右段显示的那一个）：点击与主 pane 互换。
    fn split_pane_tab(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = self.theme;
        let Some(split) = self.split else {
            return gpui::div().into_any_element();
        };
        let Some(index) = self.tab_index(split.tab_id) else {
            return gpui::div().into_any_element();
        };
        let focused = self.focused_pane == Pane::Split;
        let Some(entry) = self.tabs.get(index) else {
            return gpui::div().into_any_element();
        };
        let dirty = entry.item.editor.read(cx).is_dirty();
        let pinned = entry.pinned;
        let title =
            entry.item.title.clone().unwrap_or_else(|| {
                tab_title(entry.item.editor.read(cx).meta().path.as_deref(), dirty)
            });
        let tab_id = entry.item.id;
        gpui::div()
            .flex()
            .items_center()
            .h_full()
            .child(
                // 焦点竖条：焦点在副 pane 时亮起
                gpui::div()
                    .w(px(2.))
                    .h_full()
                    .flex_none()
                    .bg(rgb(if focused { theme.blue } else { theme.surface })),
            )
            .child(
                gpui::div()
                    .id("split-tab")
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_3()
                    .h_full()
                    .flex_shrink_0()
                    .bg(rgb(theme.body_bg))
                    .text_size(px(12.))
                    .text_color(rgb(theme.fg))
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|root, _: &MouseDownEvent, window, cx| {
                            root.swap_panes(window, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            if let Some(editor) = root.close_tab_by_id(tab_id, cx) {
                                editor.read(cx).focus(window);
                                root.sync_window_title(window, cx);
                            }
                        }),
                    )
                    .when(pinned, |tab| {
                        tab.child(
                            gpui::div()
                                .flex_none()
                                .text_size(px(10.))
                                .text_color(rgb(theme.muted))
                                .child("📌"),
                        )
                    })
                    .child(gpui::div().size(px(6.)).rounded(px(3.)).bg(if dirty {
                        rgb(theme.blue).into()
                    } else {
                        gpui::transparent_black()
                    }))
                    .child(
                        gpui::div()
                            .max_w(px(200.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(title),
                    )
                    .child(
                        gpui::div()
                            .id("split-tab-close")
                            .ml_1()
                            .px_1()
                            .text_color(rgb(theme.muted))
                            .cursor(CursorStyle::PointingHand)
                            .hover(|style| style.bg(rgb(theme.body_bg)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    if let Some(editor) = root.close_tab_by_id(tab_id, cx) {
                                        editor.read(cx).focus(window);
                                        root.sync_window_title(window, cx);
                                    }
                                }),
                            )
                            .child("×"),
                    ),
            )
            .into_any_element()
    }

    /// 生成标签栏里的全部标签元素（可被多条标签栏复用）。
    fn tab_items(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let theme = self.theme;
        let active = self.tabs.active_index();
        let mut items: Vec<gpui::AnyElement> = Vec::new();
        for (index, entry) in self.tabs.iter().enumerate() {
            let is_active = index == active;
            let pinned = entry.pinned;
            let dirty = entry.item.editor.read(cx).is_dirty();
            let title = entry.item.title.clone().unwrap_or_else(|| {
                tab_title(entry.item.editor.read(cx).meta().path.as_deref(), dirty)
            });
            let tab_id = entry.item.id;
            items.push(
                gpui::div()
                    .id(("tab", index))
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_3()
                    .h_full()
                    .flex_shrink_0()
                    .bg(rgb(if is_active {
                        theme.body_bg
                    } else {
                        theme.surface
                    }))
                    .border_color(rgb(theme.blue))
                    .when(is_active, |tab| tab.border_t_2())
                    .text_size(px(12.))
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                            root.activate_index(index, window, cx)
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |root, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            tab_menu::open(root, index, event.position, window, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            if let Some(editor) = root.close_tab_by_id(tab_id, cx) {
                                editor.read(cx).focus(window);
                                root.sync_window_title(window, cx);
                            }
                        }),
                    )
                    .on_drag(TabDrag(index), |_, _, _, cx| cx.new(|_| TabDragGhost))
                    .on_drag_move(cx.listener(
                        move |root, event: &DragMoveEvent<TabDrag>, _, cx| {
                            let to = root.tab_drop_index(index, event.event.position, cx);
                            if to.is_some_and(|to| root.tabs.reorder(index, to)) {
                                cx.notify();
                            }
                        },
                    ))
                    .when(pinned, |tab| {
                        tab.child(
                            gpui::div()
                                .flex_none()
                                .text_size(px(10.))
                                .text_color(rgb(theme.muted))
                                .child("📌"),
                        )
                    })
                    .child(gpui::div().size(px(6.)).rounded(px(3.)).bg(if dirty {
                        rgb(theme.blue).into()
                    } else {
                        gpui::transparent_black()
                    }))
                    .child(
                        gpui::div()
                            .max_w(px(200.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(rgb(if is_active { theme.fg } else { theme.muted }))
                            .child(title),
                    )
                    .child(
                        gpui::div()
                            .id(("tab-close", index))
                            .ml_1()
                            .px_1()
                            .text_color(rgb(theme.muted))
                            .cursor(CursorStyle::PointingHand)
                            .hover(|style| style.bg(rgb(theme.body_bg)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    if let Some(editor) = root.close_tab_by_id(tab_id, cx) {
                                        editor.read(cx).focus(window);
                                        root.sync_window_title(window, cx);
                                    }
                                }),
                            )
                            .child("×"),
                    )
                    .into_any_element(),
            );
        }

        items
    }

    /// 左右分屏时的顶部标签栏：一条，但按 pane 比例分成左右两段。
    ///
    /// 左段显示主 pane 的标签（可滚动、右键菜单、拖拽排序），
    /// 右段显示副 pane 的标签（只有当前那一个）。两段之间留一条细分隔线，
    /// 视觉上与下方的编辑区分栏对齐。
    fn render_split_horizontal_strip(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = self.theme;
        let Some(split) = self.split else {
            return self.render_tab_strip(cx).into_any_element();
        };
        let ratio = split.ratio;

        // 左段：复用全局标签栏的标签列表（含侧栏按钮），但去掉新建按钮，
        // 让它只占左 pane 的宽度；新建按钮放到整条的右端。
        let mut left_scroll = gpui::div()
            .id("split-left-scroll")
            .flex()
            .items_center()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .overflow_x_scroll()
            .track_scroll(&self.tab_scroll);
        left_scroll = left_scroll.children(self.tab_items(cx));

        let left = gpui::div()
            .w(gpui::relative(ratio))
            .h_full()
            .min_w(px(0.))
            .flex()
            .items_center()
            .overflow_hidden()
            .child(self.sidebar_toggle_button(cx))
            .child(left_scroll);

        // 右段：只画副 pane 的标签，不需要滚动
        let right = gpui::div()
            .flex_1()
            .h_full()
            .min_w(px(0.))
            .flex()
            .items_center()
            .overflow_hidden()
            .child(self.split_pane_tab(cx));

        gpui::div()
            .id("split-top-strip")
            .flex()
            .items_center()
            .h(px(32.))
            .flex_none()
            .bg(rgb(theme.surface))
            .border_b_1()
            .border_color(rgb(theme.overlay))
            .child(left)
            // 与编辑区分隔条对齐的细分隔线
            .child(
                gpui::div()
                    .w(px(1.))
                    .h_full()
                    .flex_none()
                    .bg(rgb(theme.overlay)),
            )
            .child(right)
            .child(self.new_tab_button(cx))
            .into_any_element()
    }
    fn render_tab_strip(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let mut strip = gpui::div()
            .flex()
            .items_center()
            .h(px(32.))
            .bg(rgb(theme.surface))
            .border_b_1()
            .border_color(rgb(theme.overlay))
            .overflow_hidden();

        strip = strip.child(
            gpui::div()
                .id("tab-sidebar-toggle")
                .px_2()
                .h_full()
                .flex()
                .items_center()
                .flex_shrink_0()
                .border_r_1()
                .border_color(rgb(theme.overlay))
                .text_size(px(13.))
                .text_color(rgb(if self.sidebar_open {
                    theme.fg
                } else {
                    theme.muted
                }))
                .cursor(CursorStyle::PointingHand)
                .hover(|style| style.bg(rgb(theme.body_bg)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|root, _: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        root.toggle_sidebar(window, cx);
                    }),
                )
                .child("≡"),
        );

        // 标签过多时横向滚动：滚轮 / 触控板平移，激活标签自动滚入视野。
        let mut scroll = gpui::div()
            .id("tab-scroll")
            .flex()
            .items_center()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .overflow_x_scroll()
            .track_scroll(&self.tab_scroll);

        scroll = scroll.children(self.tab_items(cx));
        strip = strip.child(scroll);

        strip.child(
            gpui::div()
                .id("tab-new")
                .px_3()
                .h_full()
                .flex()
                .items_center()
                .flex_shrink_0()
                .text_size(px(14.))
                .text_color(rgb(theme.muted))
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|root, _: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        root.new_tab(window, cx);
                    }),
                )
                .child("+"),
        )
    }

    /// 启动恢复提示（模态框）：列出待恢复文档，只能选择「恢复全部」或「丢弃」。
    fn render_recovery_modal(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let prompt = self.recovery.as_ref()?;
        let theme = self.theme;
        let count = prompt.docs.len();
        let shown: Vec<gpui::Div> = prompt
            .docs
            .iter()
            .take(6)
            .map(|doc| {
                gpui::div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .child(
                        gpui::div()
                            .size(px(5.))
                            .rounded(px(2.5))
                            .bg(rgb(theme.blue)),
                    )
                    .child(
                        gpui::div()
                            .text_color(rgb(theme.fg))
                            .child(doc.display_name()),
                    )
                    .child(
                        gpui::div()
                            .text_size(px(11.))
                            .max_w(px(300.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(rgb(theme.muted))
                            .child(
                                doc.path
                                    .as_ref()
                                    .map(|path| path.display().to_string())
                                    .unwrap_or_else(|| "未命名文档".to_string()),
                            ),
                    )
            })
            .collect();
        let more = count.saturating_sub(shown.len());

        let card = gpui::div()
            .w(px(520.))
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
                    .text_size(px(15.))
                    .text_color(rgb(theme.fg))
                    .child(format!("发现 {count} 个未保存的文档")),
            )
            .child(
                gpui::div()
                    .text_size(px(12.))
                    .text_color(rgb(theme.muted))
                    .child(
                        "上次退出可能是异常中断。恢复会用快照内容替换当前内容，并标记为未保存；\
                     丢弃则保留磁盘上的原文件。",
                    ),
            )
            .child(gpui::div().flex().flex_col().gap_1().children(shown))
            .when(more > 0, |card| {
                card.child(
                    gpui::div()
                        .text_size(px(11.))
                        .text_color(rgb(theme.muted))
                        .child(format!("…另有 {more} 个")),
                )
            })
            .child(
                gpui::div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .mt_2()
                    .child(
                        gpui::div()
                            .id("recovery-discard")
                            .px_3()
                            .py_1()
                            .rounded(px(4.))
                            .border_1()
                            .border_color(rgb(theme.overlay))
                            .text_size(px(12.))
                            .text_color(rgb(theme.fg))
                            .cursor(CursorStyle::PointingHand)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|root, _: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    root.discard_recovery(window, cx);
                                }),
                            )
                            .child("丢弃"),
                    )
                    .child(
                        gpui::div()
                            .id("recovery-restore")
                            .px_3()
                            .py_1()
                            .rounded(px(4.))
                            .bg(rgb(theme.blue))
                            .text_size(px(12.))
                            .text_color(rgb(nn_ui::theme::on_accent(theme.blue)))
                            .cursor(CursorStyle::PointingHand)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|root, _: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    root.restore_all_recovery(window, cx);
                                }),
                            )
                            .child(format!("恢复全部（{count}）")),
                    ),
            );

        Some(
            gpui::div()
                .absolute()
                .top(px(0.))
                .left(px(0.))
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::rgba(theme.modal_backdrop))
                .track_focus(&self.modal_focus)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
                )
                .child(card)
                .into_any_element(),
        )
    }
}

/// 冲突面板上的小按钮。
fn panel_button(theme: Theme, label: &str, primary: bool) -> gpui::Div {
    let base = gpui::div()
        // 主按钮用 12px 横内边距（px_3），次级 8px（px_2）。
        .px(px(if primary { 12. } else { 8. }))
        .py_1()
        .rounded(px(nn_ui::theme::RADIUS_ROW))
        .border_1()
        .border_color(rgb(if primary { theme.blue } else { theme.overlay }))
        .text_size(px(nn_ui::theme::FS_BODY))
        .text_color(rgb(if primary {
            nn_ui::theme::on_accent(theme.blue)
        } else {
            theme.fg
        }))
        .cursor(CursorStyle::PointingHand)
        .child(label.to_string());
    if primary {
        base.bg(rgb(theme.blue))
            .hover(|style| style.bg(gpui::rgba(theme.blue << 8 | 0xE6)))
    } else {
        // 次级按钮静置透明（不再常驻 body_bg），hover 才给底色反馈。
        base.hover(|style| style.bg(rgb(theme.body_bg)))
    }
}

/// 标签标题：文件名；无路径为「未命名」。
fn tab_title(path: Option<&Path>, dirty: bool) -> String {
    let name = path
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "未命名".to_string());
    if dirty { format!("{name} *") } else { name }
}

impl gpui::Render for Root {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        // 性能埋点：首帧渲染完成 → 冷启动耗时（幂等，仅 NN_PERF 开启时记录）。
        nn_ui::perf::record_startup_if_first();
        // 面包屑需要大纲：按修订号懒刷新（不每帧拷贝全文）。
        self.ensure_outline(cx);
        let active = self.active_editor();
        let divider = self.render_split_divider(cx);
        // ---- 编辑区：单 pane 或分屏 ----
        let split_editor = self.split_editor();
        // 副 pane 的标签栏提前渲染（闭包内不能再借 &mut Context）。
        // 副 pane 标签栏只用于**上下分屏**：左右分屏时两侧共用顶部那条（按比例分段）。
        let vertical_split = self
            .split
            .is_some_and(|split| split.axis == SplitAxis::Vertical);
        let split_strip: std::rc::Rc<std::cell::RefCell<Option<gpui::AnyElement>>> =
            std::rc::Rc::new(std::cell::RefCell::new(if vertical_split {
                self.render_split_tab_strip(cx)
            } else {
                None
            }));
        // pane 容器：尺寸完全由外层决定（单 pane 时 flex_1 铺满，
        // 分屏时由各自的 w / flex_1 指定），这里只负责交互与强调色。
        let make_pane = |editor: Option<Entity<CodeEditor>>,
                         pane: Pane,
                         has_strip: bool,
                         cx: &mut Context<Self>| {
            let focused = self.focused_pane == pane;
            gpui::div()
                .size_full()
                .min_w(px(0.))
                .min_h(px(0.))
                .flex()
                .flex_col()
                .relative()
                // 点击任一侧即把焦点切到该 pane（与编辑器自身的点击不冲突，
                // 事件先冒泡到编辑器，编辑器已自行聚焦）
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                        if root.focused_pane != pane {
                            root.set_focused_pane(pane, window, cx);
                        }
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |root, event: &MouseDownEvent, window, cx| {
                        if root.modal_open() {
                            return;
                        }
                        let Some(editor) = (match pane {
                            Pane::Split => root.split_editor(),
                            Pane::Main => root.active_editor(),
                        }) else {
                            return;
                        };
                        if editor.update(cx, |editor, cx| {
                            editor.prepare_context_menu(event.position, cx)
                        }) {
                            editor_menu::open(root, event.position, window, cx);
                        }
                    }),
                )
                // 分屏时副 pane 自带标签栏（主 pane 用顶部的全局标签栏）
                .when(has_strip, |pane| {
                    let strip = split_strip.borrow_mut().take();
                    pane.children(strip)
                })
                // 无标签栏时用顶部细线提示焦点（有标签栏时由标签栏左侧竖条表达）
                .when(focused && self.split.is_some() && !has_strip, |pane| {
                    pane.border_t_2().border_color(rgb(self.theme.blue))
                })
                .child(gpui::div().flex_1().min_h(px(0.)).flex().children(editor))
        };
        let pane_area = match split_editor {
            Some(split) => {
                let main = make_pane(active.clone(), Pane::Main, false, cx);
                let side = make_pane(Some(split), Pane::Split, vertical_split, cx);
                let split_state = self.split.expect("上面已确认存在");
                let ratio = split_state.ratio;
                // 左右分屏：主轴横向，第一块用 w(ratio)；上下分屏：主轴纵向，用 h(ratio)。
                let horizontal = split_state.axis == SplitAxis::Horizontal;
                let mut container = gpui::div().flex_1().min_h(px(0.));
                container = if horizontal {
                    container.flex()
                } else {
                    container.flex().flex_col()
                };
                let first = if horizontal {
                    gpui::div()
                        .w(gpui::relative(ratio))
                        .h_full()
                        .min_w(px(0.))
                        .flex()
                        .child(main)
                } else {
                    gpui::div()
                        .h(gpui::relative(ratio))
                        .w_full()
                        .min_h(px(0.))
                        .flex()
                        .child(main)
                };
                let second = if horizontal {
                    gpui::div()
                        .flex_1()
                        .min_w(px(0.))
                        .h_full()
                        .flex()
                        .child(side)
                } else {
                    gpui::div()
                        .flex_1()
                        .min_h(px(0.))
                        .w_full()
                        .flex()
                        .child(side)
                };
                container
                    .child(first)
                    .child(divider)
                    .child(second)
                    .into_any_element()
            }
            None => gpui::div()
                .flex_1()
                .min_h(px(0.))
                .flex()
                .child(make_pane(active.clone(), Pane::Main, false, cx))
                .into_any_element(),
        };
        let bar = menu_bar::bar(self, cx);
        // 顶部标签栏：左右分屏时按 pane 比例分成两段，其余情况用常规单条。
        let strip = if self
            .split
            .is_some_and(|split| split.axis == SplitAxis::Horizontal)
        {
            self.render_split_horizontal_strip(cx)
        } else {
            self.render_tab_strip(cx).into_any_element()
        };
        let breadcrumb_theme = self.theme;
        let breadcrumb_targets = self.breadcrumb_targets(cx);
        let breadcrumb = (!breadcrumb_targets.is_empty()).then(|| {
            let mut row = gpui::div()
                .flex()
                .items_center()
                .h(px(22.))
                .px_3()
                .gap_1()
                .text_size(px(11.))
                .text_color(rgb(breadcrumb_theme.muted))
                .bg(rgb(breadcrumb_theme.surface))
                .border_b_1()
                .border_color(rgb(breadcrumb_theme.overlay))
                .overflow_hidden()
                .whitespace_nowrap();
            for (depth, (line, label)) in breadcrumb_targets.into_iter().enumerate() {
                if depth > 0 {
                    row = row.child(gpui::div().child("›"));
                }
                row = row.child(
                    gpui::div()
                        .id(("breadcrumb", depth))
                        .px_1()
                        .rounded(px(3.))
                        .cursor(CursorStyle::PointingHand)
                        .hover(|style| style.bg(rgb(breadcrumb_theme.body_bg)))
                        .text_color(rgb(breadcrumb_theme.fg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                                root.jump_to_outline_line(line, window, cx);
                            }),
                        )
                        .child(label),
                );
            }
            row
        });
        let conflicts = self.render_conflict_panel(cx);
        let status_bar = self.render_status_bar(cx);
        let quick_open = quick_open::render(self, cx);
        let goto_line = goto_line::render(self, cx);
        let editor_menu = editor_menu::render(self, cx);
        let tab_menu = tab_menu::render(self, cx);
        let global_search = global_search::render(self, cx);
        let toolbox = toolbox::render(self, cx);
        let encoding_picker = encoding_picker::render(self, cx);
        let language_picker = language_picker::render(self, cx);
        let command_palette = command_palette::render(self, cx);
        let goto_symbol = goto_symbol::render(self, cx);
        let keyrefs = keyrefs::render(self, cx);
        let about = about::render(self, cx);
        let sidebar_menu = sidebar::render_menu(self, cx);
        let git_row_menu = git_panel::render_row_menu(self, cx);
        let git_commit_menu = git_panel::render_commit_menu(self, cx);
        let git_stash_menu = git_panel::render_stash_menu(self, cx);
        let sidebar_prompt = sidebar::render_prompt(self, cx);
        let backdrop = menu_bar::backdrop(self, cx);
        let dropdown = menu_bar::dropdown(self, cx);
        let modal = self
            .render_recovery_modal(cx)
            .or_else(|| settings_ui::render(self, cx))
            .or_else(|| git_panel::render_confirm(self, cx))
            .or_else(|| git_panel::render_prompt(self, cx));
        // 侧栏 = 活动栏（竖排图标导航，固定宽度）+ 内容区（文件树 / 大纲）
        let sidebar = self.sidebar_open.then(|| {
            let content = match self.sidebar_pane {
                SidebarPane::Outline => {
                    self.refresh_outline(cx);
                    outline::render(self, cx).into_any_element()
                }
                SidebarPane::Git => git_panel::render(self, cx),
                SidebarPane::Files => sidebar::render(self, cx).into_any_element(),
            };
            // Git 分区与其它分区一致，最小宽度沿用全局 MIN_WIDTH（220px）；
            // 窄栏下由标题/主题省略号与滚动条保证可读，不再强制 360px。
            let width = self.sidebar.width();
            gpui::div()
                .flex()
                .h_full()
                .child(sidebar::activity_bar(self, cx))
                .child(
                    gpui::div()
                        .w(px(width))
                        .h_full()
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .bg(rgb(self.theme.surface))
                        .child(content),
                )
                .child(sidebar::render_divider(self, cx))
        });
        let drop_root = cx.entity().downgrade();
        gpui::div()
            .relative()
            .size_full()
            // 根容器铺主题底色：否则未被各分区覆盖的条带（如底部状态栏）会露出
            // gpui 窗口默认的深色清屏色，在浅色主题下表现为一条深色底。
            .bg(rgb(self.theme.bg))
            .flex()
            .flex_col()
            .key_context("Root")
            .on_action(cx.listener(Self::on_new_tab))
            .on_action(cx.listener(Self::on_open_tab))
            .on_action(cx.listener(Self::on_close_tab))
            .on_action(cx.listener(Self::on_next_tab))
            .on_action(cx.listener(Self::on_prev_tab))
            .on_action(cx.listener(Self::on_save_as))
            .on_action(cx.listener(Self::on_toggle_settings))
            .on_action(cx.listener(Self::on_save_active))
            .on_action(cx.listener(Self::on_save_all))
            .on_action(cx.listener(Self::on_reopen_closed_tab))
            .on_action(cx.listener(Self::on_nav_back))
            .on_action(cx.listener(Self::on_nav_forward))
            .on_action(cx.listener(Self::on_quit_app))
            .on_action(cx.listener(Self::on_zoom_in))
            .on_action(cx.listener(Self::on_zoom_out))
            .on_action(cx.listener(Self::on_zoom_reset))
            .on_action(cx.listener(Self::on_toggle_word_wrap))
            .on_action(cx.listener(Self::on_toggle_fullscreen))
            .on_action(cx.listener(Self::on_toggle_zen))
            .on_action(cx.listener(Self::on_quick_open))
            .on_action(cx.listener(Self::on_quick_open_accept))
            .on_action(cx.listener(Self::on_quick_open_cancel))
            .on_action(cx.listener(Self::on_command_palette))
            .on_action(cx.listener(Self::on_command_palette_accept))
            .on_action(cx.listener(Self::on_command_palette_cancel))
            .on_action(cx.listener(Self::on_goto_symbol))
            .on_action(cx.listener(Self::on_goto_symbol_accept))
            .on_action(cx.listener(Self::on_goto_symbol_cancel))
            .on_action(cx.listener(Self::on_goto_line))
            .on_action(cx.listener(Self::on_goto_line_accept))
            .on_action(cx.listener(Self::on_goto_line_cancel))
            .on_action(cx.listener(Self::on_editor_menu_cancel))
            .on_action(cx.listener(Self::on_global_search))
            .on_action(cx.listener(Self::on_global_search_accept))
            .on_action(cx.listener(Self::on_global_search_cancel))
            .on_action(cx.listener(Self::on_toggle_toolbox))
            .on_action(cx.listener(Self::on_toggle_outline))
            .on_action(cx.listener(Self::on_toggle_split))
            .on_action(cx.listener(Self::on_toggle_split_vertical))
            .on_action(cx.listener(Self::on_swap_panes))
            .on_action(cx.listener(Self::on_focus_main_pane))
            .on_action(cx.listener(Self::on_focus_split_pane))
            .on_action(cx.listener(Self::on_toolbox_run))
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(Self::on_toggle_git_panel))
            .on_action(cx.listener(Self::on_git_confirm_cancel))
            .on_action(cx.listener(Self::on_git_history_up))
            .on_action(cx.listener(Self::on_git_history_down))
            .on_action(cx.listener(Self::on_git_history_range_up))
            .on_action(cx.listener(Self::on_git_history_range_down))
            .on_action(cx.listener(Self::on_git_history_open))
            .on_action(cx.listener(Self::on_git_history_cancel))
            .on_action(cx.listener(Self::on_git_toggle_stage))
            .on_action(cx.listener(Self::on_git_discard_selected))
            .on_action(cx.listener(Self::on_git_commit))
            .on_action(cx.listener(Self::on_focus_sidebar))
            .on_action(cx.listener(Self::on_sidebar_up))
            .on_action(cx.listener(Self::on_sidebar_down))
            .on_action(cx.listener(Self::on_sidebar_left))
            .on_action(cx.listener(Self::on_sidebar_right))
            .on_action(cx.listener(Self::on_sidebar_activate))
            .on_action(cx.listener(Self::on_sidebar_escape))
            .on_action(cx.listener(Self::on_sidebar_prompt_accept))
            .on_action(cx.listener(Self::on_sidebar_prompt_cancel))
            .on_drop::<gpui::ExternalPaths>(move |paths, window, cx| {
                let dropped: Vec<PathBuf> = paths.paths().to_vec();
                if dropped.is_empty() {
                    return;
                }
                if let Some(root) = drop_root.upgrade() {
                    root.update(cx, |root, cx| {
                        for path in dropped {
                            root.open_path(path, cx);
                        }
                        root.focus_active(window, cx);
                        root.sync_window_title(window, cx);
                        cx.notify();
                    });
                }
            })
            .on_action(cx.listener(Self::on_open_menu_file))
            .on_action(cx.listener(Self::on_open_menu_edit))
            .on_action(cx.listener(Self::on_open_menu_text))
            .on_action(cx.listener(Self::on_open_menu_view))
            .on_action(cx.listener(Self::on_open_menu_help))
            .when(!self.zen, |d| d.child(bar))
            .child(
                gpui::div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .when(!self.zen, |d| d.children(sidebar))
                    .child(
                        gpui::div()
                            .flex_1()
                            .min_w(px(0.))
                            .min_h(px(0.))
                            .flex()
                            .flex_col()
                            .when(!self.zen, |d| d.child(strip))
                            .when(!self.zen, |d| d.children(breadcrumb))
                            .child(pane_area),
                    ),
            )
            .children(conflicts)
            .children(quick_open)
            .children(goto_line)
            .children(editor_menu)
            .children(tab_menu)
            .children(global_search)
            .children(toolbox)
            .children(encoding_picker)
            .children(language_picker)
            .children(command_palette)
            .children(goto_symbol)
            .children(keyrefs)
            .children(about)
            .children(sidebar_menu)
            .children(git_row_menu)
            .children(git_commit_menu)
            .children(git_stash_menu)
            .children(sidebar_prompt)
            .children(backdrop)
            .children(dropdown)
            .when(!self.zen, |d| d.child(status_bar))
            .children(modal)
            .children(self.render_toasts(cx))
    }
}

impl Root {
    // ---- 键位处理 ----

    /// 统一底部状态栏：左侧 Git 分支/同步（有仓库时），右侧活动编辑器快照。
    /// 恒常驻；编辑器自带信息条已在 make_tab 关闭，避免双条。
    fn render_status_bar(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = self.theme;
        let mut left = gpui::div()
            .flex()
            .items_center()
            .gap_2()
            .flex_1()
            .min_w(px(0.));
        if let Some((branch_label, ahead, behind)) = self.git_panel.branch_info() {
            let (sync_text, sync_color) = match (ahead, behind) {
                (0, 0) => ("✓ 已同步".to_string(), theme.green),
                (a, 0) => (format!("↑{a} 待推送"), theme.blue),
                (0, b) => (format!("↓{b} 待拉取"), theme.blue),
                (a, b) => (format!("↑{a} ↓{b}"), theme.muted),
            };
            left = left
                .child(
                    gpui::div()
                        .text_size(px(11.))
                        .text_color(rgb(theme.fg))
                        .whitespace_nowrap()
                        .child(branch_label),
                )
                .child(
                    gpui::div()
                        .px_1()
                        .rounded(px(3.))
                        .bg(rgb(theme.body_bg))
                        .text_size(px(10.))
                        .text_color(rgb(sync_color))
                        .whitespace_nowrap()
                        .child(sync_text),
                );
        }
        let right = match self.active_editor() {
            Some(editor) => {
                let snap = editor.read(cx).status_snapshot();
                let name = snap
                    .path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "（未保存）".to_string());
                let dirty = if snap.dirty { " ●" } else { "" };
                let next_eol = match snap.eol.as_str() {
                    "LF" => LineEnding::Crlf,
                    "CRLF" => LineEnding::Cr,
                    _ => LineEnding::Lf,
                };
                let read_only = editor.read(cx).is_read_only();
                gpui::div()
                    .flex()
                    .items_center()
                    .flex_none()
                    .gap_2()
                    .text_size(px(11.))
                    .text_color(rgb(theme.muted))
                    .whitespace_nowrap()
                    .child(format!("{name}{dirty}"))
                    // 只读标识：状态栏可见，否则开了只读会像「键盘失灵」。
                    .children(read_only.then(|| {
                        gpui::div()
                            .px_1()
                            .rounded(px(3.))
                            .bg(rgb(theme.body_bg))
                            .text_color(rgb(theme.blue))
                            .child("只读")
                    }))
                    .child(format!("行 {}, 列 {}", snap.line, snap.col))
                    // 语言 chip：点击切换语言模式
                    .child(
                        gpui::div()
                            .id("sb-language")
                            .px_1()
                            .rounded(px(3.))
                            .cursor(CursorStyle::PointingHand)
                            .hover(|style| style.bg(rgb(theme.body_bg)))
                            .text_color(rgb(theme.fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|root, _: &MouseDownEvent, window, cx| {
                                    crate::language_picker::open(root, window, cx)
                                }),
                            )
                            .child(snap.language.clone()),
                    )
                    // 编码 chip：点击打开编码选择器
                    .child(
                        gpui::div()
                            .id("sb-encoding")
                            .px_1()
                            .rounded(px(3.))
                            .cursor(CursorStyle::PointingHand)
                            .hover(|style| style.bg(rgb(theme.body_bg)))
                            .text_color(rgb(theme.fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|root, _: &MouseDownEvent, window, cx| {
                                    crate::encoding_picker::open(root, window, cx)
                                }),
                            )
                            .child(snap.encoding.clone()),
                    )
                    // EOL chip：点击循环 LF → CRLF → CR
                    .child(
                        gpui::div()
                            .id("sb-eol")
                            .px_1()
                            .rounded(px(3.))
                            .cursor(CursorStyle::PointingHand)
                            .hover(|style| style.bg(rgb(theme.body_bg)))
                            .text_color(rgb(theme.fg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |root, _: &MouseDownEvent, _window, cx| {
                                    root.set_active_eol(next_eol, cx)
                                }),
                            )
                            .child(snap.eol.clone()),
                    )
                    .child(snap.indent.clone())
                    .child(format!(
                        "{} 行 · {} 字 · {} 词",
                        snap.line_count, snap.chars, snap.words
                    ))
                    .children(
                        (snap.selection_chars > 0)
                            .then(|| format!("已选 {} 字", snap.selection_chars)),
                    )
            }
            None => gpui::div().flex_none(),
        };
        gpui::div()
            .h(px(nn_ui::theme::BAR_THIN))
            .px_2()
            .bg(rgb(theme.surface))
            .flex()
            .items_center()
            .gap_2()
            .border_t_1()
            .border_color(rgb(theme.overlay))
            .child(left)
            .child(right)
            .into_any_element()
    }

    fn modal_open(&self) -> bool {
        self.recovery.is_some()
            || self.settings_open
            || self.quick_open.is_some()
            || self.goto_line.is_some()
            || self.editor_menu.is_some()
            || self.tab_menu.is_some()
            || self.global_search.is_some()
            || self.toolbox.is_some()
            || self.encoding_picker.is_some()
            || self.language_picker.is_some()
            || self.command_palette.is_some()
            || self.goto_symbol.is_some()
            || self.keyrefs_open
            || self.about_open
            || self.sidebar_prompt.is_some()
            || self.git_confirm.is_some()
            || self.git_prompt.is_some()
    }

    fn on_toggle_git_panel(
        &mut self,
        _: &ToggleGitPanel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        git_panel::toggle(self, cx);
        if git_panel::is_visible(self) {
            window.focus(&self.git_list_focus);
        } else {
            self.focus_active(window, cx);
        }
    }

    fn on_git_history_up(&mut self, _: &GitHistoryUp, _: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_pane != SidebarPane::Git
            || self.git_panel.diff.is_some()
            || self.git_panel.commit_detail.is_some()
        {
            return;
        }
        if self.git_panel.view == git_panel::GitView::Changes {
            git_panel::navigate_changes(self, -1, false, false, cx);
            return;
        }
        let count = git_panel::filtered_log(self, cx).len();
        self.git_panel.history_selected = Some(match self.git_panel.history_selected {
            Some(index) if index > 0 => index - 1,
            _ => count.saturating_sub(1),
        });
        if let Some(ix) = git_panel::history_selected_child_index(self, cx) {
            self.git_panel.history_scroll.scroll_to_item(ix);
        }
        cx.notify();
    }

    fn on_git_history_down(&mut self, _: &GitHistoryDown, _: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_pane != SidebarPane::Git
            || self.git_panel.diff.is_some()
            || self.git_panel.commit_detail.is_some()
        {
            return;
        }
        if self.git_panel.view == git_panel::GitView::Changes {
            git_panel::navigate_changes(self, 1, false, false, cx);
            return;
        }
        let count = git_panel::filtered_log(self, cx).len();
        self.git_panel.history_selected = Some(match self.git_panel.history_selected {
            Some(index) if index + 1 < count => index + 1,
            _ => 0,
        });
        if let Some(ix) = git_panel::history_selected_child_index(self, cx) {
            self.git_panel.history_scroll.scroll_to_item(ix);
        }
        cx.notify();
    }

    fn on_git_history_range_up(
        &mut self,
        _: &GitHistoryRangeUp,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_pane != SidebarPane::Git
            || self.git_panel.diff.is_some()
            || self.git_panel.commit_detail.is_some()
            || self.git_panel.view != git_panel::GitView::Changes
        {
            return;
        }
        git_panel::navigate_changes(self, -1, true, false, cx);
    }

    fn on_git_history_range_down(
        &mut self,
        _: &GitHistoryRangeDown,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_pane != SidebarPane::Git
            || self.git_panel.diff.is_some()
            || self.git_panel.commit_detail.is_some()
            || self.git_panel.view != git_panel::GitView::Changes
        {
            return;
        }
        git_panel::navigate_changes(self, 1, true, false, cx);
    }

    fn on_git_history_open(&mut self, _: &GitHistoryOpen, _: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_pane != SidebarPane::Git
            || self.git_panel.diff.is_some()
            || self.git_panel.commit_detail.is_some()
        {
            return;
        }
        if self.git_panel.view == git_panel::GitView::Changes {
            git_panel::open_selected_change(self, cx);
            return;
        }
        let entries = git_panel::filtered_log(self, cx);
        let index = self.git_panel.history_selected.unwrap_or(0);
        if let Some(entry) = entries.get(index) {
            self.git_panel.history_selected = Some(index);
            git_panel::open_commit_detail(self, entry.clone(), cx);
        }
    }

    fn on_git_history_cancel(
        &mut self,
        _: &GitHistoryCancel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_pane != SidebarPane::Git {
            return;
        }
        git_panel::escape(self, window, cx);
    }

    fn on_git_toggle_stage(&mut self, _: &GitToggleStage, _: &mut Window, cx: &mut Context<Self>) {
        if self.sidebar_pane != SidebarPane::Git
            || self.git_panel.view != git_panel::GitView::Changes
            || self.git_panel.diff.is_some()
        {
            return;
        }
        git_panel::toggle_selected_stage(self, cx);
    }

    fn on_git_discard_selected(
        &mut self,
        _: &GitDiscardSelected,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar_pane != SidebarPane::Git
            || self.git_panel.view != git_panel::GitView::Changes
            || self.git_panel.diff.is_some()
        {
            return;
        }
        git_panel::discard_selected_change(self, cx);
    }

    fn on_git_commit(&mut self, _: &GitCommit, _: &mut Window, cx: &mut Context<Self>) {
        git_panel::commit_from_input(self, cx);
    }

    fn on_git_confirm_cancel(
        &mut self,
        _: &GitConfirmCancel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.git_confirm.is_some() {
            self.git_confirm = None;
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    fn on_toggle_outline(
        &mut self,
        _: &ToggleOutline,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_open() {
            return;
        }
        // 未打开侧栏时先打开；已在大纲则切回文件树
        let next = if !self.sidebar_open {
            SidebarPane::Outline
        } else if self.sidebar_pane == SidebarPane::Outline {
            SidebarPane::Files
        } else {
            SidebarPane::Outline
        };
        self.sidebar_open = true;
        self.set_sidebar_pane(next, cx);
        cx.notify();
    }
    fn on_toggle_split(&mut self, _: &ToggleSplit, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_split(SplitAxis::Horizontal, window, cx);
    }

    fn on_toggle_split_vertical(
        &mut self,
        _: &ToggleSplitVertical,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_split(SplitAxis::Vertical, window, cx);
    }

    fn on_swap_panes(&mut self, _: &SwapPanes, window: &mut Window, cx: &mut Context<Self>) {
        self.swap_panes(window, cx);
    }

    fn on_focus_main_pane(
        &mut self,
        _: &FocusMainPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_focused_pane(Pane::Main, window, cx);
    }

    fn on_focus_split_pane(
        &mut self,
        _: &FocusSplitPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_focused_pane(Pane::Split, window, cx);
    }
    fn on_new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        self.new_tab(window, cx);
    }

    fn on_open_tab(&mut self, _: &OpenTab, _: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        self.prompt_open(cx);
    }

    fn on_close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        // 分屏且焦点在副 pane：只关副 pane 显示的标签（等价于收起右半）
        if self.focused_pane == Pane::Split
            && let Some(split) = self.split
        {
            if let Some(index) = self.tab_index(split.tab_id) {
                self.close_tab_at(index, window, cx);
            }
            return;
        }
        self.close_active(window, cx);
    }

    fn on_next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        self.activate_relative(1, window, cx);
    }

    fn on_prev_tab(&mut self, _: &PrevTab, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        self.activate_relative(-1, window, cx);
    }

    fn on_save_as(&mut self, _: &SaveAs, _: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        if let Some(id) = self.tabs.active_item().map(|tab| tab.id) {
            self.start_save_as(id, false, cx);
        }
    }

    fn on_toggle_settings(
        &mut self,
        _: &ToggleSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_open {
            self.close_settings(window, cx);
        } else {
            self.open_settings(window, cx);
        }
    }

    fn on_toggle_sidebar(
        &mut self,
        _: &ToggleSidebar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_open() {
            return;
        }
        self.toggle_sidebar(window, cx);
    }

    fn on_save_active(&mut self, _: &SaveActive, _: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        self.save_active(cx);
    }

    fn on_quit_app(&mut self, _: &QuitApp, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        self.quit(window, cx);
    }

    fn on_zoom_in(&mut self, _: &ZoomIn, _: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        self.zoom(1.0, cx);
    }

    fn on_zoom_out(&mut self, _: &ZoomOut, _: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        self.zoom(-1.0, cx);
    }

    fn on_zoom_reset(&mut self, _: &ZoomReset, _: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        self.settings.font_size = 14.0;
        self.settings.line_height = 21.0;
        self.apply_settings(cx);
    }

    fn on_toggle_word_wrap(&mut self, _: &ToggleWordWrap, _: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        self.settings.word_wrap = !self.settings.word_wrap;
        self.apply_settings(cx);
    }

    fn on_toggle_fullscreen(
        &mut self,
        _: &ToggleFullscreen,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.toggle_fullscreen();
    }

    fn on_toggle_zen(&mut self, _: &ToggleZen, _: &mut Window, cx: &mut Context<Self>) {
        if self.modal_open() {
            return;
        }
        self.zen = !self.zen;
        cx.notify();
    }

    fn on_open_menu_file(&mut self, _: &OpenMenuFile, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_menu(menu_bar::MenuKind::File, cx);
    }

    fn on_open_menu_edit(&mut self, _: &OpenMenuEdit, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_menu(menu_bar::MenuKind::Edit, cx);
    }

    fn on_open_menu_text(&mut self, _: &OpenMenuText, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_menu(menu_bar::MenuKind::Text, cx);
    }

    fn on_open_menu_view(&mut self, _: &OpenMenuView, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_menu(menu_bar::MenuKind::View, cx);
    }

    fn on_open_menu_help(&mut self, _: &OpenMenuHelp, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_menu(menu_bar::MenuKind::Help, cx);
    }

    fn on_goto_symbol(&mut self, _: &GotoSymbol, window: &mut Window, cx: &mut Context<Self>) {
        goto_symbol::open(self, window, cx);
    }

    fn on_goto_symbol_accept(
        &mut self,
        _: &GotoSymbolAccept,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        goto_symbol::accept(self, window, cx);
    }

    fn on_goto_symbol_cancel(
        &mut self,
        _: &GotoSymbolCancel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        goto_symbol::close(self, window, cx);
    }

    fn on_command_palette(
        &mut self,
        _: &CommandPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        command_palette::open(self, window, cx);
    }

    fn on_command_palette_accept(
        &mut self,
        _: &CommandPaletteAccept,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        command_palette::accept(self, window, cx);
    }

    fn on_command_palette_cancel(
        &mut self,
        _: &CommandPaletteCancel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        command_palette::close(self, window, cx);
    }

    fn on_quick_open(&mut self, _: &QuickOpen, window: &mut Window, cx: &mut Context<Self>) {
        quick_open::open(self, window, cx);
    }

    fn on_quick_open_accept(
        &mut self,
        _: &QuickOpenAccept,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        quick_open::accept(self, window, cx);
    }

    fn on_quick_open_cancel(
        &mut self,
        _: &QuickOpenCancel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        quick_open::close(self, window, cx);
    }

    fn on_goto_line(&mut self, _: &GoToLine, window: &mut Window, cx: &mut Context<Self>) {
        if self.goto_line.is_some() {
            goto_line::close(self, window, cx);
            return;
        }
        if self.modal_open() {
            return;
        }
        goto_line::open(self, window, cx);
    }

    fn on_goto_line_accept(
        &mut self,
        _: &GoToLineAccept,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.record_nav(cx);
        goto_line::accept(self, window, cx);
    }

    fn on_goto_line_cancel(
        &mut self,
        _: &GoToLineCancel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        goto_line::close(self, window, cx);
    }

    fn on_editor_menu_cancel(
        &mut self,
        _: &EditorMenuCancel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 同一个 Esc 键位服务两种右键菜单：谁开着就关谁
        if self.tab_menu.is_some() {
            tab_menu::close(self, window, cx);
        } else {
            editor_menu::close(self, window, cx);
        }
    }

    fn on_global_search(&mut self, _: &GlobalSearch, window: &mut Window, cx: &mut Context<Self>) {
        global_search::open(self, window, cx);
    }

    fn on_global_search_accept(
        &mut self,
        _: &GlobalSearchAccept,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        global_search::accept(self, window, cx);
    }

    fn on_global_search_cancel(
        &mut self,
        _: &GlobalSearchCancel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        global_search::close(self, window, cx);
    }

    fn on_toggle_toolbox(
        &mut self,
        _: &ToggleToolbox,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_open() && self.toolbox.is_none() {
            return;
        }
        toolbox::open(self, window, cx);
    }

    fn on_toolbox_run(&mut self, _: &ToolboxRun, _: &mut Window, cx: &mut Context<Self>) {
        if self.toolbox.is_some() {
            self.toolbox_run(cx);
        }
    }
}

impl Root {
    /// 供自测使用：标签数量与活动索引。
    fn tab_state(&self) -> (usize, usize) {
        (self.tabs.len(), self.tabs.active_index())
    }

    /// 供自测使用：设置面板是否打开。
    fn settings_is_open(&self) -> bool {
        self.settings_open
    }

    /// 供自测使用：是否有菜单展开。
    fn menu_is_open(&self) -> bool {
        self.open_menu.is_some()
    }

    /// 供自测使用：最近一次 minimap 实际绘制的线条数。
    fn minimap_painted_lines(&self, cx: &gpui::App) -> usize {
        self.active_editor()
            .map(|editor| editor.read(cx).minimap_painted_lines())
            .unwrap_or(0)
    }
    /// 供自测使用：minimap 开关当前是否开启。
    fn minimap_enabled(&self, cx: &gpui::App) -> bool {
        self.active_editor()
            .is_some_and(|editor| editor.read(cx).prefs().show_minimap)
    }
    /// 供自测使用：当前活动标签 id。
    fn active_tab_id(&self) -> Option<u64> {
        self.tabs.active_item().map(|tab| tab.id)
    }

    /// 供自测使用：当前侧栏分区（0 = 文件，1 = 大纲）。
    fn sidebar_pane_index(&self) -> usize {
        match self.sidebar_pane {
            SidebarPane::Files => 0,
            SidebarPane::Outline => 1,
            SidebarPane::Git => 2,
        }
    }

    /// 供自测使用：当前大纲条目数。
    fn outline_item_count(&self) -> usize {
        self.outline.items().len()
    }
    /// 供自测使用：是否处于分屏。
    fn split_is_open(&self) -> bool {
        self.split.is_some()
    }

    /// 供自测使用：副 pane 显示的标签 id。
    fn split_tab_id(&self) -> Option<u64> {
        self.split.map(|split| split.tab_id)
    }

    /// 供自测使用：副 pane 是否使用自己的标签栏（上下分屏为真，左右分屏为假）。
    ///
    /// 左右分屏时两侧共用顶部那条（按比例分段），所以不需要独立标签栏。
    fn split_needs_own_strip(&self) -> bool {
        self.split
            .is_some_and(|split| split.axis == SplitAxis::Vertical)
    }
    /// 供自测使用：副 pane 标签栏当前是否可渲染（分屏且标签存在）。
    fn split_strip_ready(&self) -> bool {
        self.split
            .is_some_and(|split| self.tab_index(split.tab_id).is_some())
    }
    /// 供自测使用：分屏方向（0 = 左右，1 = 上下，None = 未分屏）。
    fn split_axis_index(&self) -> Option<usize> {
        self.split.map(|split| match split.axis {
            SplitAxis::Horizontal => 0,
            SplitAxis::Vertical => 1,
        })
    }
    /// 供自测使用：编辑区域右键菜单是否打开。
    fn editor_menu_is_open(&self) -> bool {
        self.editor_menu.is_some()
    }

    /// 供自测使用：全局搜索面板是否打开。
    fn global_search_is_open(&self) -> bool {
        self.global_search.is_some()
    }

    /// 供自测使用：全局搜索结果数（展开后的行数）。
    fn global_search_hit_count(&self) -> usize {
        self.global_search
            .as_ref()
            .map(|state| state.filtered.len())
            .unwrap_or(0)
    }

    /// 供自测使用：工具箱是否打开。
    fn toolbox_is_open(&self) -> bool {
        self.toolbox.is_some()
    }

    /// 供自测使用：工具箱输出文本。
    fn toolbox_output(&self) -> Option<String> {
        self.toolbox.as_ref().map(|state| state.output.clone())
    }
}

/// 超过此字节数不再启用语法高亮（syntect 全量解析会拖慢打开与滚动）。
const HIGHLIGHT_MAX_BYTES: usize = 4 * 1024 * 1024;

/// 读取源文件，产出内存文档与元信息。
/// 编码链路：BOM → UTF-8 严格校验 → chardetng 嗅探（nn-core::decode）。
fn load_path(path: &Path) -> Result<LoadedFile, String> {
    // 图片 / 二进制文件不以文本方式打开：把巨量不可读字节当成超长行送去整形 /
    // 高亮会让界面卡死，这里按扩展名先挡一刀。
    if let Some(ext) = path.extension().and_then(|ext| ext.to_str())
        && is_binary_extension(ext)
    {
        return Err(format!("不支持以文本打开 .{ext} 文件（图片 / 二进制）"));
    }
    let bytes = std::fs::read(path).map_err(|err| err.to_string())?;
    // 扩展名不可靠时再按内容兜底：含 NUL 视为二进制，直接拒绝而非勉强当文本打开。
    if is_binary(&bytes) {
        return Err("疑似二进制文件（含 NUL 字节），不支持以文本方式打开".to_string());
    }
    let mut warning = None;
    let decoded = decode(&bytes);
    if decoded.had_errors {
        warning = Some(format!("按 {} 解码存在非法字节", decoded.encoding.label()));
    }
    let eol = detect_line_ending(&decoded.text);
    let normalized = normalize_to_lf(&decoded.text);
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let language = detect_language(
        &file_name,
        &normalized.chars().take(4096).collect::<String>(),
    );
    // 超大文件降级为纯文本：syntect 全量解析在这个量级会明显拖慢打开与滚动，
    // 计划书风险表约定「超大文件降级为纯文本无高亮」。阈值取 4MB（约 10 万行代码）。
    let language = if bytes.len() > HIGHLIGHT_MAX_BYTES {
        warning = Some(match warning {
            Some(prev) => format!("{prev}；文件超过 4MB，已关闭语法高亮"),
            None => "文件超过 4MB，已关闭语法高亮".to_string(),
        });
        PLAIN
    } else {
        language
    };
    tracing::info!(
        path = %path.display(),
        encoding = %decoded.encoding.label(),
        language = %language.id,
        bytes = bytes.len(),
        "打开文件"
    );
    Ok(LoadedFile {
        doc: TextDocument::new(&normalized),
        meta: DocumentMeta {
            path: Some(path.to_path_buf()),
            encoding: decoded.encoding,
            eol,
            language,
        },
        warning,
    })
}

/// 由恢复快照构造文档：正文取自快照，编码 / 换行尽量沿用磁盘上的原文件。
fn recovered_loaded(doc: &RecoveryDoc) -> LoadedFile {
    // 快照里记录了编码 / 换行时优先采信；旧快照回退到磁盘原文件，再不行 UTF-8/LF
    let snapshot_encoding = doc.encoding.as_deref().and_then(EncodingId::from_id);
    let snapshot_eol = doc.eol.as_deref().and_then(LineEnding::from_id);
    let (encoding, eol) = match (snapshot_encoding, snapshot_eol) {
        (Some(encoding), Some(eol)) => (encoding, eol),
        (fallback_encoding, fallback_eol) => {
            let disk = doc
                .path
                .as_deref()
                .and_then(|path| std::fs::read(path).ok())
                .map(|bytes| {
                    let decoded = decode(&bytes);
                    (decoded.encoding, detect_line_ending(&decoded.text))
                })
                .unwrap_or((EncodingId::Utf8, LineEnding::Lf));
            (
                fallback_encoding.unwrap_or(disk.0),
                fallback_eol.unwrap_or(disk.1),
            )
        }
    };
    let file_name = doc
        .path
        .as_ref()
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let language = detect_language(
        &file_name,
        &doc.content.chars().take(4096).collect::<String>(),
    );
    LoadedFile {
        doc: TextDocument::new(&doc.content),
        meta: DocumentMeta {
            path: doc.path.clone(),
            encoding,
            eol,
            language,
        },
        warning: None,
    }
}

/// 未命名文档（空白）。
fn blank_file() -> LoadedFile {
    LoadedFile {
        doc: TextDocument::new(""),
        meta: DocumentMeta {
            path: None,
            encoding: EncodingId::Utf8,
            eol: LineEnding::Lf,
            language: detect_language("未命名.txt", ""),
        },
        warning: None,
    }
}

/// 内置演示文本（中文注释 + Rust 代码，供高亮与 IME 验证）。
fn demo() -> LoadedFile {
    let text = "// NextNote 演示文本\n// 用 fcitx5 在这里输入中文验证 IME；Ctrl+Z 撤销、Ctrl+Y 重做、Ctrl+F 查找。\n// Ctrl+N 新建标签、Ctrl+W 关闭、Ctrl+Tab 切换。\n\nfn main() {\n    let msg = \"你好，世界\";\n    let numbers = vec![1, 2, 3];\n    for n in numbers {\n        println!(\"{msg} {n}\");\n    }\n}\n\nstruct Point {\n    x: f64,\n    y: f64,\n}\n";
    LoadedFile {
        doc: TextDocument::new(text),
        meta: DocumentMeta {
            path: None,
            encoding: EncodingId::Utf8,
            eol: LineEnding::Lf,
            language: detect_language("demo.rs", text),
        },
        warning: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 编辑器上下文比 Root 深：同一按键两处都绑时，编辑器动作会盖掉应用动作。
    /// 例如 VL5 曾把「跳转到配对括号」绑到 Ctrl+Shift+\\，导致上下分屏静默失效。
    #[test]
    fn editor_keybindings_do_not_shadow_app_keybindings() {
        let editor = nn_ui::editor::keybindings();
        let app = app_keybindings();
        let chord = |kb: &KeyBinding| {
            kb.keystrokes()
                .iter()
                .map(|k| {
                    // secondary 在 macOS 上是 cmd-、其他平台是 ctrl-；统一成 secondary-
                    // 再比较，避免断言随平台漂移。
                    k.unparse()
                        .replacen("cmd-", "secondary-", 1)
                        .replacen("ctrl-", "secondary-", 1)
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        let context = |kb: &KeyBinding| kb.predicate().map(|p| p.to_string()).unwrap_or_default();
        // 允许的重复：Ctrl+S 两侧都是保存；Ctrl+Enter 已用 !CompactEditor 区分场景。
        let mut overlaps: Vec<String> = Vec::new();
        for e in &editor {
            if context(e) != "CodeEditor" {
                continue;
            }
            for a in &app {
                if context(a) == "Root" && chord(e) == chord(a) {
                    overlaps.push(chord(e));
                }
            }
        }
        overlaps.sort();
        overlaps.dedup();
        assert_eq!(
            overlaps,
            vec!["secondary-s".to_string()],
            "编辑器键位不应覆盖应用级键位（重叠项：{overlaps:?}）"
        );
    }

    #[test]
    fn cli_actions_are_recognized_before_gui_start() {
        let arg = |s: &str| vec![s.to_string()];
        assert_eq!(parse_cli(&[]), CliAction::RunFiles);
        assert_eq!(parse_cli(&arg("--version")), CliAction::Version);
        assert_eq!(parse_cli(&arg("-V")), CliAction::Version);
        assert_eq!(parse_cli(&arg("--help")), CliAction::Help);
        assert_eq!(parse_cli(&arg("-h")), CliAction::Help);
        // 普通文件路径原样交给启动流程（哪怕名字里带 version 字样）。
        assert_eq!(parse_cli(&arg("notes.txt")), CliAction::RunFiles);
        assert_eq!(parse_cli(&arg("--version.txt")), CliAction::RunFiles);
        // 与文件混排时也优先响应信息类参数，不打开任何窗口。
        let mixed = vec!["a.txt".to_string(), "--help".to_string()];
        assert_eq!(parse_cli(&mixed), CliAction::Help);
    }

    #[test]
    fn keybinding_override_action_lookup() {
        assert!(app_action_binding("secondary-shift-u", "save", Some("Root")).is_some());
        assert!(app_action_binding("secondary-shift-u", "command_palette", Some("Root")).is_some());
        assert!(app_action_binding("secondary-shift-u", "no_such_action", Some("Root")).is_none());
    }

    #[test]
    fn recovered_snapshot_prefers_saved_encoding_and_eol() {
        let dir =
            std::env::temp_dir().join(format!("nextnote-recovered-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("note.txt");
        std::fs::write(&path, "磁盘内容").unwrap();

        let snapshot = storage::RecoveryDoc {
            id: 1,
            path: Some(path.clone()),
            content: "快照内容\n".to_string(),
            saved_at: 0,
            encoding: Some("gbk".to_string()),
            eol: Some("crlf".to_string()),
        };
        let loaded = recovered_loaded(&snapshot);
        assert_eq!(loaded.meta.encoding, EncodingId::Gbk, "优先采信快照编码");
        assert_eq!(loaded.meta.eol, LineEnding::Crlf, "优先采信快照换行");
        assert_eq!(loaded.doc.text(), "快照内容\n");

        // 旧快照没有编码 / 换行字段：回退到磁盘原文件
        let legacy = storage::RecoveryDoc {
            encoding: None,
            eol: None,
            ..snapshot
        };
        let loaded = recovered_loaded(&legacy);
        assert_eq!(loaded.meta.encoding, EncodingId::Utf8);
        assert_eq!(loaded.meta.eol, LineEnding::Lf);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 超大文件必须降级为纯文本（计划书风险表的约定），小文件保持语法高亮。
    #[test]
    fn oversized_file_falls_back_to_plain_text() {
        let dir =
            std::env::temp_dir().join(format!("nextnote-oversize-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // 小文件：保持 Rust 语言
        let small = dir.join("small.rs");
        std::fs::write(&small, "fn main() {}\n").unwrap();
        let loaded = load_path(&small).unwrap();
        assert_eq!(loaded.meta.language.id, "rust");
        assert!(loaded.warning.is_none(), "小文件不应有降级提示");

        // 超过阈值：降级为纯文本并给出提示
        let big = dir.join("big.rs");
        let body = "// padding line\n".repeat(HIGHLIGHT_MAX_BYTES / 16 + 1024);
        std::fs::write(&big, &body).unwrap();
        let loaded = load_path(&big).unwrap();
        assert_eq!(loaded.meta.language.id, "plain", "超大文件应降级为纯文本");
        let warning = loaded.warning.expect("应提示已关闭高亮");
        assert!(
            warning.contains("语法高亮"),
            "提示文案应说明高亮已关闭：{warning}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 方向语义：同方向再按 = 收起，异方向 = 换布局。
    ///
    /// 这里只断言模型层的判断（`toggle_split` 需要窗口与上下文，放自测探针覆盖），
    /// 避免把纯逻辑也拖进 GPUI 环境。
    #[test]
    fn split_axis_distinguishes_directions() {
        let horizontal = SplitPane {
            tab_id: 1,
            ratio: 0.5,
            axis: SplitAxis::Horizontal,
        };
        let vertical = SplitPane {
            axis: SplitAxis::Vertical,
            ..horizontal
        };
        // 同方向 → toggle_split 会收起；判断依据就是 axis 相等
        assert_eq!(horizontal.axis, SplitAxis::Horizontal);
        assert_eq!(vertical.axis, SplitAxis::Vertical);
        assert_ne!(horizontal.axis, vertical.axis, "两种布局必须可区分");
    }

    #[test]
    fn split_pane_is_copy_and_compares_by_value() {
        let a = SplitPane {
            tab_id: 7,
            ratio: 0.5,
            axis: SplitAxis::Horizontal,
        };
        let b = SplitPane {
            axis: SplitAxis::Vertical,
            ..a
        };
        assert_ne!(a, b, "方向不同应视为不同布局");
        assert_eq!(a, a, "Copy 语义下自比较恒等");
    }

    /// 键名与真实按键的 key 必须一致：Linux 上 `\` 键产生的 key 是字面量 `"\\"`，
    /// 不是 `"backslash"`（见 gpui `platform/linux/platform.rs` 的 `Keystroke::from_xkb`：
    /// `Keysym::backslash => "\\".to_owned()`）。
    ///
    /// 这个测试把「绑定字符串 → 解析出的 key」钉住，避免再写出匹配不上的键位。
    #[test]
    fn split_keybindings_parse_to_the_keys_the_os_actually_sends() {
        use gpui::Keystroke;
        let parse = |source: &str| Keystroke::parse(source).expect("合法键位");

        // 左右分屏：与 app_keybindings 中的绑定字符串一致（secondary-\\）
        let horizontal = parse("secondary-\\");
        assert!(
            horizontal.modifiers.secondary(),
            "secondary 应解析为保证修饰键（macOS 为 cmd，其余为 ctrl）"
        );
        assert_eq!(horizontal.key, "\\");

        // 上下分屏：Shift 下 keysym 变成 bar，key 是 "|"（绑定 secondary-shift-|）
        let vertical = parse("secondary-shift-|");
        assert!(vertical.modifiers.secondary() && vertical.modifiers.shift);
        assert_eq!(vertical.key, "|");
    }

    /// 标点类快捷键同样要绑「真实 key」，不是 keysym 名称。
    ///
    /// gpui 的 `Keystroke::from_xkb` 把 `Keysym::comma` 映射成 `","`，
    /// 所以 `secondary-comma` 解析出的 key 是 `"comma"`，与真实按键不匹配。
    /// 本测试钉住这个事实，防止再写出打不开的设置面板。
    #[test]
    fn punctuation_keybindings_use_the_literal_key() {
        use gpui::Keystroke;
        let parse = |source: &str| Keystroke::parse(source).expect("合法键位");

        // 名称写法解析出的 key 是名称本身——这就是失配根源
        assert_eq!(parse("secondary-comma").key, "comma");
        // 字符写法解析出的 key 与 OS 发送的一致
        assert_eq!(parse("secondary-,").key, ",");
        assert_eq!(parse("secondary-=").key, "=");
        assert_eq!(parse("secondary--").key, "-");
    }
}
