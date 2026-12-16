//! 应用内菜单栏（文件 / 编辑 / 文本 / 视图 / 帮助）。
//!
//! GPUI 0.2 在 Linux 上只把 `App::set_menus` 存起来、不绘制原生菜单，所以菜单栏
//! 由本模块自绘：顶部一条 28px 的菜单条 + 打开时叠加的下拉面板。
//! 菜单项与快捷键**共用同一套实现**（编辑命令走 `CodeEditor::run_command`，
//! 应用命令直接调 `Root` 的方法），避免两套逻辑各坏一边。

use std::path::Path;

use gpui::{CursorStyle, MouseButton, MouseDownEvent, prelude::*, px, rgb};
use nn_core::LineEnding;
use nn_ui::Theme;

use crate::{Root, storage};

/// 顶层菜单。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MenuKind {
    File,
    Edit,
    Text,
    View,
    Help,
}

impl MenuKind {
    pub(super) const ALL: [MenuKind; 5] = [
        MenuKind::File,
        MenuKind::Edit,
        MenuKind::Text,
        MenuKind::View,
        MenuKind::Help,
    ];

    /// 菜单栏显示名（走翻译层；中文下即硬编码中文）。
    fn label(self) -> &'static str {
        match self {
            MenuKind::File => crate::i18n::t("menu.file"),
            MenuKind::Edit => crate::i18n::t("menu.edit"),
            MenuKind::Text => crate::i18n::t("menu.text"),
            MenuKind::View => crate::i18n::t("menu.view"),
            MenuKind::Help => crate::i18n::t("menu.help"),
        }
    }

    fn index(self) -> usize {
        match self {
            MenuKind::File => 0,
            MenuKind::Edit => 1,
            MenuKind::Text => 2,
            MenuKind::View => 3,
            MenuKind::Help => 4,
        }
    }

    fn entries(self) -> &'static [MenuEntry] {
        match self {
            MenuKind::File => FILE_MENU,
            MenuKind::Edit => EDIT_MENU,
            MenuKind::Text => TEXT_MENU,
            MenuKind::View => VIEW_MENU,
            MenuKind::Help => HELP_MENU,
        }
    }
}

/// 菜单命令（与快捷键动作解耦，便于菜单 / 自动化共用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MenuCommand {
    NewTab,
    Open,
    /// 打开文件夹…（切换工作区根）。
    OpenFolder,
    /// 关闭文件夹（侧栏进入空态）。
    CloseFolder,
    QuickOpen,
    Encoding,
    Save,
    SaveAs,
    SaveAll,
    Language,
    ExportHtml,
    RevertActiveFile,
    CloseTab,
    ReopenClosed,
    Quit,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    ToggleComment,
    ToggleBlockComment,
    TransformUpper,
    TransformLower,
    TransformTitle,
    TransformCamel,
    TransformPascal,
    TransformSnake,
    TransformKebab,
    TransformConstant,
    SortLines,
    SortLinesDesc,
    SortLinesIgnoreCase,
    SortLinesByLength,
    DedupeLines,
    ReverseLines,
    RemoveBlankLines,
    TrimTrailingWhitespace,
    TabsToSpaces,
    SpacesToTabs,
    JoinLines,
    InsertLineAbove,
    InsertLineBelow,
    DeleteToLineEnd,
    DeleteToLineStart,
    TransposeChars,
    GoToLine,
    GlobalSearch,
    ToggleToolbox,
    Find,
    FindNext,
    FindPrev,
    Replace,
    ToggleBookmark,
    NextBookmark,
    PrevBookmark,
    ToggleSidebar,
    FocusSidebar,
    ToggleGitPanel,
    Fold,
    Unfold,
    FoldAll,
    UnfoldAll,
    SetEolLf,
    SetEolCrlf,
    SetEolCr,
    Settings,
    ToggleLineNumbers,
    ToggleWhitespace,
    ToggleTrailingWhitespace,
    ToggleRuler,
    ToggleCurrentLine,
    ToggleMinimap,
    ToggleSplit,
    ToggleOutline,
    ToggleSplitVertical,
    SwapPanes,
    ToggleHangingIndent,
    ToggleWordWrap,
    ToggleCursorBlink,
    ToggleLigatures,
    ToggleReadOnly,
    RevealActiveFile,
    CopyFilePath,
    CopyRelativePath,
    ThemeSystem,
    ThemeLight,
    ThemeDark,
    ZoomIn,
    ZoomOut,
    About,
    /// 在文件管理器中打开日志目录。
    OpenLogDir,
    /// 帮助 → 键位速查页。
    KeyRefs,
    /// 渲染时展开为「最近文件」动态列表（本身不可点击）。
    RecentPlaceholder,
    OpenRecent(usize),
    ClearRecents,
}

/// 菜单项上的勾选状态来源。
#[derive(Debug, Clone, Copy)]
enum Check {
    None,
    LineNumbers,
    Whitespace,
    TrailingWhitespace,
    Ruler,
    CurrentLine,
    Minimap,
    Split,
    SplitVertical,
    Outline,
    HangingIndent,
    WordWrap,
    CursorBlink,
    Ligatures,
    ReadOnly,
    Sidebar,
    GitPanel,
    Theme(&'static str),
    Eol(&'static str),
}

struct MenuEntry {
    label: &'static str,
    shortcut: Option<&'static str>,
    command: MenuCommand,
    check: Check,
    separator_before: bool,
}

const fn item(
    label: &'static str,
    shortcut: Option<&'static str>,
    command: MenuCommand,
) -> MenuEntry {
    MenuEntry {
        label,
        shortcut,
        command,
        check: Check::None,
        separator_before: false,
    }
}

const fn item_after_sep(
    label: &'static str,
    shortcut: Option<&'static str>,
    command: MenuCommand,
) -> MenuEntry {
    MenuEntry {
        label,
        shortcut,
        command,
        check: Check::None,
        separator_before: true,
    }
}

const fn check_item(
    label: &'static str,
    command: MenuCommand,
    check: Check,
    separator_before: bool,
) -> MenuEntry {
    MenuEntry {
        label,
        shortcut: None,
        command,
        check,
        separator_before,
    }
}

const FILE_MENU: &[MenuEntry] = &[
    item("新建标签", Some("Ctrl+N"), MenuCommand::NewTab),
    item("打开文件…", Some("Ctrl+O"), MenuCommand::Open),
    item("打开文件夹…", None, MenuCommand::OpenFolder),
    item("关闭文件夹", None, MenuCommand::CloseFolder),
    item("快速打开…", Some("Ctrl+P"), MenuCommand::QuickOpen),
    item_after_sep("最近文件", None, MenuCommand::RecentPlaceholder),
    item("编码…", None, MenuCommand::Encoding),
    item("语言模式…", None, MenuCommand::Language),
    item("在文件管理器中显示", None, MenuCommand::RevealActiveFile),
    item("复制文件路径", None, MenuCommand::CopyFilePath),
    item("复制相对路径", None, MenuCommand::CopyRelativePath),
    item("保存", Some("Ctrl+S"), MenuCommand::Save),
    item("另存为…", Some("Ctrl+Shift+S"), MenuCommand::SaveAs),
    item("全部保存", Some("Ctrl+Alt+S"), MenuCommand::SaveAll),
    item("从磁盘重新加载", None, MenuCommand::RevertActiveFile),
    item("导出为 HTML…", None, MenuCommand::ExportHtml),
    item_after_sep("关闭标签", Some("Ctrl+W"), MenuCommand::CloseTab),
    item(
        "重新打开关闭的标签",
        Some("Ctrl+Alt+T"),
        MenuCommand::ReopenClosed,
    ),
    item("退出", Some("Ctrl+Q"), MenuCommand::Quit),
];

const EDIT_MENU: &[MenuEntry] = &[
    item("撤销", Some("Ctrl+Z"), MenuCommand::Undo),
    item("重做", Some("Ctrl+Y"), MenuCommand::Redo),
    item_after_sep("剪切", Some("Ctrl+X"), MenuCommand::Cut),
    item("复制", Some("Ctrl+C"), MenuCommand::Copy),
    item("粘贴", Some("Ctrl+V"), MenuCommand::Paste),
    item("全选", Some("Ctrl+A"), MenuCommand::SelectAll),
    item("切换行注释", Some("Ctrl+/"), MenuCommand::ToggleComment),
    item(
        "切换块注释",
        Some("Ctrl+Shift+/"),
        MenuCommand::ToggleBlockComment,
    ),
    item_after_sep("合并行", Some("Ctrl+J"), MenuCommand::JoinLines),
    item(
        "在上方插入行",
        Some("Ctrl+Shift+Enter"),
        MenuCommand::InsertLineAbove,
    ),
    item(
        "在下方插入行",
        Some("Ctrl+Enter"),
        MenuCommand::InsertLineBelow,
    ),
    item("删除到行首", Some("Ctrl+U"), MenuCommand::DeleteToLineStart),
    item("删除到行尾", Some("Ctrl+K"), MenuCommand::DeleteToLineEnd),
    item("转置字符", None, MenuCommand::TransposeChars),
    item("跳转到行…", Some("Ctrl+G"), MenuCommand::GoToLine),
    item_after_sep("查找", Some("Ctrl+F"), MenuCommand::Find),
    item("全局搜索…", Some("Ctrl+Shift+F"), MenuCommand::GlobalSearch),
    item("工具箱…", Some("Ctrl+Shift+T"), MenuCommand::ToggleToolbox),
    item("查找下一个", Some("F3"), MenuCommand::FindNext),
    item("查找上一个", Some("Shift+F3"), MenuCommand::FindPrev),
    item("替换当前匹配", None, MenuCommand::Replace),
    item_after_sep("切换书签", Some("Ctrl+F2"), MenuCommand::ToggleBookmark),
    item("下一个书签", Some("F2"), MenuCommand::NextBookmark),
    item("上一个书签", Some("Shift+F2"), MenuCommand::PrevBookmark),
];

const TEXT_MENU: &[MenuEntry] = &[
    item("转为大写", None, MenuCommand::TransformUpper),
    item("转为小写", None, MenuCommand::TransformLower),
    item("标题式大小写", None, MenuCommand::TransformTitle),
    item("转 camelCase", None, MenuCommand::TransformCamel),
    item("转 PascalCase", None, MenuCommand::TransformPascal),
    item("转 snake_case", None, MenuCommand::TransformSnake),
    item("转 kebab-case", None, MenuCommand::TransformKebab),
    item("转 CONSTANT_CASE", None, MenuCommand::TransformConstant),
    item_after_sep("排序行", None, MenuCommand::SortLines),
    item("排序行（降序）", None, MenuCommand::SortLinesDesc),
    item(
        "排序行（忽略大小写）",
        None,
        MenuCommand::SortLinesIgnoreCase,
    ),
    item("按长度排序", None, MenuCommand::SortLinesByLength),
    item("去重行", None, MenuCommand::DedupeLines),
    item("反转行", None, MenuCommand::ReverseLines),
    item("删除空行", None, MenuCommand::RemoveBlankLines),
    item("修剪行尾空白", None, MenuCommand::TrimTrailingWhitespace),
    item_after_sep("Tab 缩进转空格", None, MenuCommand::TabsToSpaces),
    item("空格缩进转 Tab", None, MenuCommand::SpacesToTabs),
];

const VIEW_MENU: &[MenuEntry] = &[
    item("设置…", Some("Ctrl+,"), MenuCommand::Settings),
    check_item(
        "显示行号",
        MenuCommand::ToggleLineNumbers,
        Check::LineNumbers,
        true,
    ),
    check_item(
        "显示空白字符",
        MenuCommand::ToggleWhitespace,
        Check::Whitespace,
        false,
    ),
    check_item(
        "行尾空白标记",
        MenuCommand::ToggleTrailingWhitespace,
        Check::TrailingWhitespace,
        false,
    ),
    check_item("长行标尺", MenuCommand::ToggleRuler, Check::Ruler, false),
    check_item(
        "当前行高亮",
        MenuCommand::ToggleCurrentLine,
        Check::CurrentLine,
        false,
    ),
    check_item("缩略图", MenuCommand::ToggleMinimap, Check::Minimap, false),
    check_item(
        "自动换行",
        MenuCommand::ToggleWordWrap,
        Check::WordWrap,
        false,
    ),
    check_item(
        "光标闪烁",
        MenuCommand::ToggleCursorBlink,
        Check::CursorBlink,
        false,
    ),
    check_item(
        "字体连字",
        MenuCommand::ToggleLigatures,
        Check::Ligatures,
        false,
    ),
    check_item(
        "只读模式",
        MenuCommand::ToggleReadOnly,
        Check::ReadOnly,
        false,
    ),
    check_item(
        "悬挂缩进",
        MenuCommand::ToggleHangingIndent,
        Check::HangingIndent,
        false,
    ),
    check_item("侧边栏", MenuCommand::ToggleSidebar, Check::Sidebar, false),
    check_item(
        "Git 面板",
        MenuCommand::ToggleGitPanel,
        Check::GitPanel,
        false,
    ),
    check_item("大纲", MenuCommand::ToggleOutline, Check::Outline, false),
    check_item("左右分屏", MenuCommand::ToggleSplit, Check::Split, true),
    check_item(
        "上下分屏",
        MenuCommand::ToggleSplitVertical,
        Check::SplitVertical,
        false,
    ),
    check_item("交换窗格", MenuCommand::SwapPanes, Check::None, false),
    item(
        "聚焦侧边栏",
        Some("Ctrl+Shift+E"),
        MenuCommand::FocusSidebar,
    ),
    item_after_sep("折叠当前区域", Some("Ctrl+Shift+["), MenuCommand::Fold),
    item("展开当前区域", Some("Ctrl+Shift+]"), MenuCommand::Unfold),
    item("全部折叠", None, MenuCommand::FoldAll),
    item("全部展开", None, MenuCommand::UnfoldAll),
    check_item("换行符：LF", MenuCommand::SetEolLf, Check::Eol("lf"), true),
    check_item(
        "换行符：CRLF",
        MenuCommand::SetEolCrlf,
        Check::Eol("crlf"),
        false,
    ),
    check_item("换行符：CR", MenuCommand::SetEolCr, Check::Eol("cr"), false),
    item_after_sep("放大字号", Some("Ctrl+="), MenuCommand::ZoomIn),
    item("缩小字号", Some("Ctrl+-"), MenuCommand::ZoomOut),
    check_item(
        "主题：跟随系统",
        MenuCommand::ThemeSystem,
        Check::Theme("system"),
        true,
    ),
    check_item(
        "主题：亮色",
        MenuCommand::ThemeLight,
        Check::Theme("light"),
        false,
    ),
    check_item(
        "主题：暗色",
        MenuCommand::ThemeDark,
        Check::Theme("dark"),
        false,
    ),
];

const HELP_MENU: &[MenuEntry] = &[
    item("关于 NextNote", None, MenuCommand::About),
    item("键位速查", None, MenuCommand::KeyRefs),
    item("打开日志目录", None, MenuCommand::OpenLogDir),
];

/// 菜单条高度（下拉面板从这个高度开始）。
const BAR_HEIGHT: f32 = 28.0;
/// 品牌区宽度，菜单项从这里之后开始排。
const BRAND_WIDTH: f32 = 84.0;
/// 每个顶层菜单的固定宽度（下拉面板靠它定位）。
const MENU_WIDTH: f32 = 56.0;

/// 顶部菜单条（只画不弹；下拉由 [`dropdown`] 叠在最上层）。
pub(super) fn bar(root: &Root, cx: &mut gpui::Context<Root>) -> gpui::Div {
    let theme = root.theme;
    let mut bar = gpui::div()
        .flex()
        .items_center()
        .h(px(BAR_HEIGHT))
        .flex_shrink_0()
        .bg(rgb(theme.surface))
        .border_b_1()
        .border_color(rgb(theme.overlay))
        .child(
            gpui::div()
                .w(px(BRAND_WIDTH))
                .pl_3()
                .text_size(px(12.))
                .text_color(rgb(theme.muted))
                .child("NextNote"),
        );

    for kind in MenuKind::ALL {
        let open = root.open_menu == Some(kind);
        bar = bar.child(
            gpui::div()
                .id(("menu", kind.index()))
                .w(px(MENU_WIDTH))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.))
                .text_color(rgb(if open { theme.fg } else { theme.muted }))
                .bg(rgb(if open { theme.body_bg } else { theme.surface }))
                .cursor(CursorStyle::PointingHand)
                .hover(move |style| style.bg(rgb(theme.body_bg)).text_color(rgb(theme.fg)))
                // 菜单已打开时，鼠标移到别的菜单标题即切换过去（常规菜单栏行为）。
                .on_mouse_move(cx.listener(move |root, _: &gpui::MouseMoveEvent, _, cx| {
                    if !root.modal_open()
                        && root.open_menu.is_some()
                        && root.open_menu != Some(kind)
                    {
                        root.open_menu = Some(kind);
                        cx.notify();
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                        if root.modal_open() {
                            return;
                        }
                        root.open_menu = if root.open_menu == Some(kind) {
                            None
                        } else {
                            Some(kind)
                        };
                        cx.notify();
                    }),
                )
                .child(kind.label()),
        );
    }
    // 右侧独立工具箱入口（与左侧菜单并列，不占菜单下拉定位）
    bar = bar.child(gpui::div().flex_1()).child(
        gpui::div()
            .id("menu-toolbox")
            .h_full()
            .px_3()
            .flex()
            .items_center()
            .gap_1()
            .border_l_1()
            .border_color(rgb(theme.overlay))
            .text_size(px(12.))
            .text_color(rgb(if root.toolbox.is_some() {
                theme.blue
            } else {
                theme.muted
            }))
            .bg(rgb(if root.toolbox.is_some() {
                theme.body_bg
            } else {
                theme.surface
            }))
            .cursor(CursorStyle::PointingHand)
            .hover(|style| style.bg(rgb(theme.body_bg)).text_color(rgb(theme.fg)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _: &MouseDownEvent, window, cx| {
                    if root.modal_open() && root.toolbox.is_none() {
                        return;
                    }
                    window.dispatch_action(Box::new(crate::ToggleToolbox), cx);
                }),
            )
            .child("工具箱"),
    );
    bar
}

/// 点菜单外的任意位置关闭（铺在内容之上、菜单条之下，保留菜单条点击切换）。
pub(super) fn backdrop(root: &Root, cx: &mut gpui::Context<Root>) -> Option<gpui::AnyElement> {
    root.open_menu?;
    Some(
        gpui::div()
            .absolute()
            .top(px(BAR_HEIGHT))
            .left(px(0.))
            .right(px(0.))
            .bottom(px(0.))
            .bg(gpui::transparent_black())
            // 菜单打开期间挡住下层元素的命中：既拦截点击，也让底层不再出现
            // 「鼠标悬停高亮」的穿透反馈（BlockMouse 只挡鼠标交互，不影响滚动）。
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _: &MouseDownEvent, _, cx| {
                    // 关闭菜单的同时拦住这次点击，避免"点空白关菜单"顺手触发了底层内容。
                    cx.stop_propagation();
                    root.open_menu = None;
                    cx.notify();
                }),
            )
            .into_any_element(),
    )
}

/// 打开的下拉面板（绝对定位在对应菜单项下方）。
pub(super) fn dropdown(root: &Root, cx: &mut gpui::Context<Root>) -> Option<gpui::AnyElement> {
    let kind = root.open_menu?;
    let theme = root.theme;
    let settings = &root.settings;
    let mut panel = gpui::div()
        .absolute()
        .top(px(BAR_HEIGHT))
        .left(px(BRAND_WIDTH + kind.index() as f32 * MENU_WIDTH))
        .w(px(260.))
        .p_1()
        .rounded(px(6.))
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.overlay))
        .shadow_lg()
        .flex()
        .flex_col()
        // 下拉面板自身也拦住点击：点在分隔线/空白/占位项上时不应穿透到底层。
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
        );

    for (index, entry) in kind.entries().iter().enumerate() {
        // 「最近文件」占位项：展开成动态列表（含“清空最近记录”）。
        if matches!(entry.command, MenuCommand::RecentPlaceholder) {
            panel = recent_section(panel, theme, cx);
            continue;
        }
        if entry.separator_before {
            panel = panel.child(separator(theme));
        }
        let checked = match entry.check {
            Check::None => false,
            Check::LineNumbers => settings.show_line_numbers,
            Check::Whitespace => settings.show_whitespace,
            Check::TrailingWhitespace => settings.show_trailing_whitespace,
            Check::Ruler => settings.show_ruler,
            Check::CurrentLine => settings.show_current_line,
            Check::Minimap => settings.show_minimap,
            Check::Split => root
                .split
                .is_some_and(|split| split.axis == crate::SplitAxis::Horizontal),
            Check::SplitVertical => root
                .split
                .is_some_and(|split| split.axis == crate::SplitAxis::Vertical),
            Check::Outline => root.sidebar_open && root.sidebar_pane == crate::SidebarPane::Outline,
            Check::HangingIndent => settings.wrap_hanging_indent,
            Check::WordWrap => settings.word_wrap,
            Check::CursorBlink => settings.cursor_blink,
            Check::Ligatures => settings.font_ligatures,
            Check::ReadOnly => root
                .active_editor()
                .is_some_and(|editor| editor.read(cx).is_read_only()),
            Check::Sidebar => root.sidebar_open,
            Check::GitPanel => root.sidebar_open && root.sidebar_pane == crate::SidebarPane::Git,
            Check::Theme(mode) => settings.theme_mode == mode,
            Check::Eol(id) => root
                .active_editor()
                .is_some_and(|editor| editor.read(cx).eol().id() == id),
        };
        panel = panel.child(menu_row(
            theme,
            (kind.label(), index),
            crate::i18n::t(entry.label),
            entry.shortcut,
            checked,
            entry.command,
            cx,
        ));
    }
    Some(panel.into_any_element())
}

/// 最近文件菜单最多显示条数（持久化上限为 10，菜单里保留 8 条避免过高）。
const RECENT_MENU_LIMIT: usize = 8;

fn separator(theme: Theme) -> gpui::Div {
    nn_ui::components::menu_separator(theme)
}

/// 单行菜单项（静态项与最近文件动态项共用）。
fn menu_row(
    theme: Theme,
    id: (&'static str, usize),
    label: &str,
    shortcut: Option<&str>,
    checked: bool,
    command: MenuCommand,
    cx: &mut gpui::Context<Root>,
) -> gpui::Stateful<gpui::Div> {
    gpui::div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .rounded(px(3.))
        .text_size(px(12.))
        .text_color(rgb(theme.fg))
        .cursor(CursorStyle::PointingHand)
        // 悬停高亮当前菜单项（快捷键/勾选等子项保留自身颜色）。
        .hover(|style| style.bg(rgb(theme.body_bg)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                // 阻止穿透：否则点击落在侧栏上方时，底层侧栏行也会收到这次点击。
                cx.stop_propagation();
                execute(root, command, window, cx)
            }),
        )
        .child(
            gpui::div()
                .w(px(14.))
                .text_color(rgb(theme.blue))
                .child(if checked { "✓" } else { "" }),
        )
        .child(gpui::div().flex_1().child(label.to_owned()))
        .child(
            gpui::div()
                .text_size(px(11.))
                .text_color(rgb(theme.muted))
                .child(shortcut_label(shortcut)),
        )
}

/// 文件菜单里的「最近文件」区块：标题 + 最近条目 + 清空按钮。
fn recent_section(mut panel: gpui::Div, theme: Theme, cx: &mut gpui::Context<Root>) -> gpui::Div {
    panel = panel.child(separator(theme));
    panel = panel.child(
        gpui::div()
            .px_2()
            .pt_1()
            .pb_1()
            .text_size(px(11.))
            .text_color(rgb(theme.muted))
            .child("最近文件"),
    );
    let recents = storage::load_recents();
    if recents.is_empty() {
        panel = panel.child(
            gpui::div()
                .px_2()
                .py_1()
                .text_size(px(12.))
                .text_color(rgb(theme.muted))
                .child("（无最近文件）"),
        );
        return panel.child(separator(theme));
    }
    for (index, path) in recents.iter().take(RECENT_MENU_LIMIT).enumerate() {
        panel = panel.child(menu_row(
            theme,
            ("recent", index),
            &recent_label(path),
            None,
            false,
            MenuCommand::OpenRecent(index),
            cx,
        ));
    }
    panel = panel.child(separator(theme));
    panel.child(menu_row(
        theme,
        ("recent-clear", 0),
        "清空最近记录",
        None,
        false,
        MenuCommand::ClearRecents,
        cx,
    ))
}

/// 最近文件显示为「文件名 · 父目录」，过长时按字符截断。
fn recent_label(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let parent = path
        .parent()
        .and_then(|parent| parent.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty());
    let label = match parent {
        Some(parent) => format!("{name}  ·  {parent}"),
        None => name,
    };
    truncate_label(&label, 44)
}

fn truncate_label(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// 执行一条菜单命令。
pub(super) fn execute(
    root: &mut Root,
    command: MenuCommand,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<Root>,
) {
    root.open_menu = None;
    match command {
        MenuCommand::NewTab => root.new_tab(window, cx),
        MenuCommand::Open => root.prompt_open(cx),
        MenuCommand::OpenFolder => crate::sidebar::prompt_open_folder(cx),
        MenuCommand::CloseFolder => root.close_workspace_root(cx),
        MenuCommand::QuickOpen => crate::quick_open::open(root, window, cx),
        MenuCommand::Encoding => crate::encoding_picker::open(root, window, cx),
        MenuCommand::Language => crate::language_picker::open(root, window, cx),
        MenuCommand::Save => root.save_active(cx),
        MenuCommand::SaveAll => root.save_all(cx),
        MenuCommand::SaveAs => {
            if let Some(id) = root.tabs.active_item().map(|tab| tab.id) {
                root.start_save_as(id, false, cx);
            }
        }
        MenuCommand::ExportHtml => root.export_active_html(cx),
        MenuCommand::RevertActiveFile => root.revert_active_from_disk(cx),
        MenuCommand::CloseTab => root.close_active(window, cx),
        MenuCommand::ReopenClosed => root.reopen_closed_tab(window, cx),
        MenuCommand::Quit => root.quit(window, cx),
        // 编辑命令走与快捷键相同的动作派发链路（沿焦点路径冒泡到处理器），
        // 菜单和键盘不会各维护一套实现。
        MenuCommand::Undo => window.dispatch_action(Box::new(nn_ui::editor::Undo), cx),
        MenuCommand::Redo => window.dispatch_action(Box::new(nn_ui::editor::Redo), cx),
        MenuCommand::Cut => window.dispatch_action(Box::new(nn_ui::editor::Cut), cx),
        MenuCommand::Copy => window.dispatch_action(Box::new(nn_ui::editor::Copy), cx),
        MenuCommand::Paste => window.dispatch_action(Box::new(nn_ui::editor::Paste), cx),
        MenuCommand::SelectAll => window.dispatch_action(Box::new(nn_ui::editor::SelectAll), cx),
        MenuCommand::ToggleComment => {
            window.dispatch_action(Box::new(nn_ui::editor::ToggleComment), cx)
        }
        MenuCommand::ToggleBlockComment => {
            window.dispatch_action(Box::new(nn_ui::editor::ToggleBlockComment), cx)
        }
        MenuCommand::TransformUpper => {
            window.dispatch_action(Box::new(nn_ui::editor::TransformUpper), cx)
        }
        MenuCommand::TransformLower => {
            window.dispatch_action(Box::new(nn_ui::editor::TransformLower), cx)
        }
        MenuCommand::TransformTitle => {
            window.dispatch_action(Box::new(nn_ui::editor::TransformTitle), cx)
        }
        MenuCommand::TransformCamel => {
            window.dispatch_action(Box::new(nn_ui::editor::TransformCamel), cx)
        }
        MenuCommand::TransformPascal => {
            window.dispatch_action(Box::new(nn_ui::editor::TransformPascal), cx)
        }
        MenuCommand::TransformSnake => {
            window.dispatch_action(Box::new(nn_ui::editor::TransformSnake), cx)
        }
        MenuCommand::TransformKebab => {
            window.dispatch_action(Box::new(nn_ui::editor::TransformKebab), cx)
        }
        MenuCommand::TransformConstant => {
            window.dispatch_action(Box::new(nn_ui::editor::TransformConstant), cx)
        }
        MenuCommand::SortLines => window.dispatch_action(Box::new(nn_ui::editor::SortLines), cx),
        MenuCommand::SortLinesDesc => {
            window.dispatch_action(Box::new(nn_ui::editor::SortLinesDesc), cx)
        }
        MenuCommand::SortLinesIgnoreCase => {
            window.dispatch_action(Box::new(nn_ui::editor::SortLinesIgnoreCase), cx)
        }
        MenuCommand::SortLinesByLength => {
            window.dispatch_action(Box::new(nn_ui::editor::SortLinesByLength), cx)
        }
        MenuCommand::DedupeLines => {
            window.dispatch_action(Box::new(nn_ui::editor::DedupeLines), cx)
        }
        MenuCommand::ReverseLines => {
            window.dispatch_action(Box::new(nn_ui::editor::ReverseLines), cx)
        }
        MenuCommand::RemoveBlankLines => {
            window.dispatch_action(Box::new(nn_ui::editor::RemoveBlankLines), cx)
        }
        MenuCommand::TrimTrailingWhitespace => {
            window.dispatch_action(Box::new(nn_ui::editor::TrimTrailingWhitespace), cx)
        }
        MenuCommand::TabsToSpaces => {
            window.dispatch_action(Box::new(nn_ui::editor::TabsToSpaces), cx)
        }
        MenuCommand::SpacesToTabs => {
            window.dispatch_action(Box::new(nn_ui::editor::SpacesToTabs), cx)
        }
        MenuCommand::JoinLines => window.dispatch_action(Box::new(nn_ui::editor::JoinLines), cx),
        MenuCommand::InsertLineAbove => {
            window.dispatch_action(Box::new(nn_ui::editor::InsertLineAbove), cx)
        }
        MenuCommand::InsertLineBelow => {
            window.dispatch_action(Box::new(nn_ui::editor::InsertLineBelow), cx)
        }
        MenuCommand::DeleteToLineEnd => {
            window.dispatch_action(Box::new(nn_ui::editor::DeleteToLineEnd), cx)
        }
        MenuCommand::DeleteToLineStart => {
            window.dispatch_action(Box::new(nn_ui::editor::DeleteToLineStart), cx)
        }
        MenuCommand::TransposeChars => {
            window.dispatch_action(Box::new(nn_ui::editor::TransposeChars), cx)
        }
        MenuCommand::GoToLine => window.dispatch_action(Box::new(crate::GoToLine), cx),
        MenuCommand::GlobalSearch => window.dispatch_action(Box::new(crate::GlobalSearch), cx),
        MenuCommand::ToggleToolbox => window.dispatch_action(Box::new(crate::ToggleToolbox), cx),
        MenuCommand::Find => window.dispatch_action(Box::new(nn_ui::editor::Find), cx),
        MenuCommand::FindNext => window.dispatch_action(Box::new(nn_ui::editor::FindNext), cx),
        MenuCommand::FindPrev => window.dispatch_action(Box::new(nn_ui::editor::FindPrev), cx),
        MenuCommand::Replace => window.dispatch_action(Box::new(nn_ui::editor::Replace), cx),
        MenuCommand::ToggleBookmark => {
            window.dispatch_action(Box::new(nn_ui::editor::ToggleBookmark), cx)
        }
        MenuCommand::NextBookmark => {
            window.dispatch_action(Box::new(nn_ui::editor::NextBookmark), cx)
        }
        MenuCommand::PrevBookmark => {
            window.dispatch_action(Box::new(nn_ui::editor::PrevBookmark), cx)
        }
        MenuCommand::ToggleSidebar => root.toggle_sidebar(window, cx),
        MenuCommand::ToggleGitPanel => window.dispatch_action(Box::new(crate::ToggleGitPanel), cx),
        MenuCommand::ToggleSplit => window.dispatch_action(Box::new(crate::ToggleSplit), cx),
        MenuCommand::ToggleSplitVertical => {
            window.dispatch_action(Box::new(crate::ToggleSplitVertical), cx)
        }
        MenuCommand::SwapPanes => window.dispatch_action(Box::new(crate::SwapPanes), cx),
        MenuCommand::ToggleOutline => window.dispatch_action(Box::new(crate::ToggleOutline), cx),
        MenuCommand::FocusSidebar => root.focus_sidebar(window, cx),
        MenuCommand::Fold => window.dispatch_action(Box::new(nn_ui::editor::FoldAtCursor), cx),
        MenuCommand::Unfold => window.dispatch_action(Box::new(nn_ui::editor::UnfoldAtCursor), cx),
        MenuCommand::FoldAll => window.dispatch_action(Box::new(nn_ui::editor::FoldAll), cx),
        MenuCommand::UnfoldAll => window.dispatch_action(Box::new(nn_ui::editor::UnfoldAll), cx),
        MenuCommand::SetEolLf => root.set_active_eol(LineEnding::Lf, cx),
        MenuCommand::SetEolCrlf => root.set_active_eol(LineEnding::Crlf, cx),
        MenuCommand::SetEolCr => root.set_active_eol(LineEnding::Cr, cx),
        MenuCommand::Settings => root.open_settings(window, cx),
        MenuCommand::ToggleLineNumbers => root.toggle_line_numbers(cx),
        MenuCommand::ToggleWhitespace => {
            root.settings.show_whitespace = !root.settings.show_whitespace;
            root.apply_settings(cx);
        }
        MenuCommand::ToggleTrailingWhitespace => {
            root.settings.show_trailing_whitespace = !root.settings.show_trailing_whitespace;
            root.apply_settings(cx);
        }
        MenuCommand::ToggleRuler => {
            root.settings.show_ruler = !root.settings.show_ruler;
            root.apply_settings(cx);
        }
        MenuCommand::ToggleMinimap => {
            root.settings.show_minimap = !root.settings.show_minimap;
            root.apply_settings(cx);
        }
        MenuCommand::ToggleCurrentLine => {
            root.settings.show_current_line = !root.settings.show_current_line;
            root.apply_settings(cx);
        }
        MenuCommand::ToggleHangingIndent => {
            root.settings.wrap_hanging_indent = !root.settings.wrap_hanging_indent;
            root.apply_settings(cx);
        }
        MenuCommand::ToggleWordWrap => window.dispatch_action(Box::new(crate::ToggleWordWrap), cx),
        MenuCommand::ToggleCursorBlink => {
            root.settings.cursor_blink = !root.settings.cursor_blink;
            root.apply_settings(cx);
        }
        MenuCommand::ToggleLigatures => {
            root.settings.font_ligatures = !root.settings.font_ligatures;
            root.apply_settings(cx);
        }
        MenuCommand::ToggleReadOnly => {
            if let Some(editor) = root.active_editor() {
                let read_only = !editor.read(cx).is_read_only();
                editor.update(cx, |editor, cx| editor.set_read_only(read_only, cx));
            }
        }
        MenuCommand::RevealActiveFile => {
            if let Some(path) = root
                .active_editor()
                .and_then(|editor| editor.read(cx).meta().path.clone())
            {
                let _ = nn_platform::reveal_in_file_manager(&path);
            }
        }
        MenuCommand::CopyFilePath => {
            if let Some(path) = root
                .active_editor()
                .and_then(|editor| editor.read(cx).meta().path.clone())
            {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(path.display().to_string()));
            }
        }
        MenuCommand::CopyRelativePath => {
            if let Some(path) = root
                .active_editor()
                .and_then(|editor| editor.read(cx).meta().path.clone())
            {
                let shown = root
                    .sidebar
                    .root()
                    .and_then(|workspace| path.strip_prefix(workspace).ok())
                    .map(|rel| rel.display().to_string())
                    .unwrap_or_else(|| path.display().to_string());
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(shown));
            }
        }
        MenuCommand::ThemeSystem => root.set_theme_mode("system", cx),
        MenuCommand::ThemeLight => root.set_theme_mode("light", cx),
        MenuCommand::ThemeDark => root.set_theme_mode("dark", cx),
        MenuCommand::ZoomIn => root.zoom(1.0, cx),
        MenuCommand::ZoomOut => root.zoom(-1.0, cx),
        MenuCommand::RecentPlaceholder => {}
        MenuCommand::OpenRecent(index) => {
            if let Some(path) = storage::load_recents().get(index).cloned()
                && root.open_path(path, cx)
            {
                root.focus_active(window, cx);
            }
        }
        MenuCommand::ClearRecents => {
            storage::clear_recents();
            if let Some(editor) = root.active_editor() {
                editor.update(cx, |editor, cx| editor.set_status("已清空最近文件记录", cx));
            }
        }
        MenuCommand::About => crate::about::open(root, window, cx),
        MenuCommand::KeyRefs => crate::keyrefs::open(root, window, cx),
        MenuCommand::OpenLogDir => {
            crate::logging::reveal();
        }
    }
    cx.notify();
}

/// 快捷键显示：macOS 用 ⌘，其余平台 Ctrl。
pub(super) fn shortcut_label(shortcut: Option<&str>) -> String {
    let Some(shortcut) = shortcut else {
        return String::new();
    };
    if cfg!(target_os = "macos") {
        shortcut.replace("Ctrl+", "⌘")
    } else {
        shortcut.to_string()
    }
}

/// 全部可执行命令（命令面板用）：扁平化五张菜单表，跳过动态占位项与分隔项。
pub(super) fn all_commands() -> Vec<(&'static str, Option<&'static str>, MenuCommand)> {
    [FILE_MENU, EDIT_MENU, TEXT_MENU, VIEW_MENU, HELP_MENU]
        .into_iter()
        .flatten()
        .filter(|entry| {
            !matches!(entry.command, MenuCommand::RecentPlaceholder) && !entry.label.is_empty()
        })
        .map(|entry| (entry.label, entry.shortcut, entry.command))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_commands_flat_list_is_nonempty_and_excludes_placeholder() {
        let commands = all_commands();
        assert!(commands.len() > 20, "命令面板应汇总大量菜单项");
        assert!(
            commands.iter().all(|(label, _, cmd)| !label.is_empty()
                && !matches!(cmd, MenuCommand::RecentPlaceholder))
        );
        assert!(commands.iter().any(|(label, _, _)| label.contains("保存")));
    }

    #[test]
    fn every_menu_has_items_and_labels() {
        for kind in MenuKind::ALL {
            let entries = kind.entries();
            assert!(!entries.is_empty());
            assert!(
                !entries[0].separator_before,
                "{:?} 首个菜单项前不应有分隔线",
                kind
            );
            for (index, entry) in entries.iter().enumerate() {
                assert!(!entry.label.is_empty(), "{:?} 存在空标签项", kind);
                assert!(
                    index > 0 || !entry.separator_before,
                    "{:?} 首个菜单项前不应有分隔线",
                    kind
                );
            }
        }
    }

    #[test]
    fn shortcut_labels_follow_platform() {
        let label = shortcut_label(Some("Ctrl+S"));
        if cfg!(target_os = "macos") {
            assert_eq!(label, "⌘S");
        } else {
            assert_eq!(label, "Ctrl+S");
        }
        assert_eq!(shortcut_label(None), "");
    }

    #[test]
    fn recent_labels_are_compact_and_truncated() {
        assert_eq!(
            recent_label(Path::new("/home/u/proj/main.rs")),
            "main.rs  ·  proj"
        );
        assert_eq!(recent_label(Path::new("/main.rs")), "main.rs");

        let long = "长".repeat(60);
        let label = truncate_label(&long, 10);
        assert_eq!(label.chars().count(), 10);
        assert!(label.ends_with('…'));
    }

    #[test]
    fn file_menu_has_recent_section() {
        let commands: Vec<MenuCommand> = FILE_MENU.iter().map(|entry| entry.command).collect();
        assert!(commands.contains(&MenuCommand::RecentPlaceholder));
        // 最近文件区块位于“快速打开”与“编码”之间
        let quick = commands
            .iter()
            .position(|command| *command == MenuCommand::QuickOpen)
            .unwrap();
        let recent = commands
            .iter()
            .position(|command| *command == MenuCommand::RecentPlaceholder)
            .unwrap();
        let encoding = commands
            .iter()
            .position(|command| *command == MenuCommand::Encoding)
            .unwrap();
        assert!(quick < recent && recent < encoding);
    }

    #[test]
    fn view_menu_has_visual_toggles() {
        let commands: Vec<MenuCommand> = VIEW_MENU.iter().map(|entry| entry.command).collect();
        for command in [
            MenuCommand::ToggleLineNumbers,
            MenuCommand::ToggleWhitespace,
            MenuCommand::ToggleTrailingWhitespace,
            MenuCommand::ToggleRuler,
            MenuCommand::ToggleCurrentLine,
            MenuCommand::ToggleMinimap,
            MenuCommand::ToggleSplit,
            MenuCommand::ToggleOutline,
            MenuCommand::ToggleHangingIndent,
        ] {
            assert!(commands.contains(&command), "视图菜单缺少 {command:?}");
        }
    }
}
