//! 应用内菜单栏（文件 / 编辑 / 视图 / 帮助）。
//!
//! GPUI 0.2 在 Linux 上只把 `App::set_menus` 存起来、不绘制原生菜单，所以菜单栏
//! 由本模块自绘：顶部一条 28px 的菜单条 + 打开时叠加的下拉面板。
//! 菜单项与快捷键**共用同一套实现**（编辑命令走 `CodeEditor::run_command`，
//! 应用命令直接调 `Root` 的方法），避免两套逻辑各坏一边。

use gpui::{CursorStyle, MouseButton, MouseDownEvent, prelude::*, px, rgb};
use nn_core::LineEnding;

use crate::Root;

/// 顶层菜单。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MenuKind {
    File,
    Edit,
    View,
    Help,
}

impl MenuKind {
    pub(super) const ALL: [MenuKind; 4] = [
        MenuKind::File,
        MenuKind::Edit,
        MenuKind::View,
        MenuKind::Help,
    ];

    fn label(self) -> &'static str {
        match self {
            MenuKind::File => "文件",
            MenuKind::Edit => "编辑",
            MenuKind::View => "视图",
            MenuKind::Help => "帮助",
        }
    }

    fn index(self) -> usize {
        match self {
            MenuKind::File => 0,
            MenuKind::Edit => 1,
            MenuKind::View => 2,
            MenuKind::Help => 3,
        }
    }

    fn entries(self) -> &'static [MenuEntry] {
        match self {
            MenuKind::File => FILE_MENU,
            MenuKind::Edit => EDIT_MENU,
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
    QuickOpen,
    Encoding,
    Save,
    SaveAs,
    CloseTab,
    Quit,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    ToggleComment,
    GoToLine,
    GlobalSearch,
    ToggleToolbox,
    Find,
    FindNext,
    FindPrev,
    Replace,
    ToggleSidebar,
    FocusSidebar,
    Fold,
    Unfold,
    FoldAll,
    UnfoldAll,
    SetEolLf,
    SetEolCrlf,
    SetEolCr,
    Settings,
    ToggleLineNumbers,
    ThemeSystem,
    ThemeLight,
    ThemeDark,
    ZoomIn,
    ZoomOut,
    About,
}

/// 菜单项上的勾选状态来源。
#[derive(Debug, Clone, Copy)]
enum Check {
    None,
    LineNumbers,
    Sidebar,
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
    item("快速打开…", Some("Ctrl+P"), MenuCommand::QuickOpen),
    item("编码…", None, MenuCommand::Encoding),
    item("保存", Some("Ctrl+S"), MenuCommand::Save),
    item("另存为…", Some("Ctrl+Shift+S"), MenuCommand::SaveAs),
    item_after_sep("关闭标签", Some("Ctrl+W"), MenuCommand::CloseTab),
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
    item("跳转到行…", Some("Ctrl+G"), MenuCommand::GoToLine),
    item_after_sep("查找", Some("Ctrl+F"), MenuCommand::Find),
    item("全局搜索…", Some("Ctrl+Shift+F"), MenuCommand::GlobalSearch),
    item("工具箱…", Some("Ctrl+Shift+T"), MenuCommand::ToggleToolbox),
    item("查找下一个", Some("F3"), MenuCommand::FindNext),
    item("查找上一个", Some("Shift+F3"), MenuCommand::FindPrev),
    item("替换当前匹配", None, MenuCommand::Replace),
];

const VIEW_MENU: &[MenuEntry] = &[
    item("设置…", Some("Ctrl+,"), MenuCommand::Settings),
    check_item(
        "显示行号",
        MenuCommand::ToggleLineNumbers,
        Check::LineNumbers,
        true,
    ),
    check_item("侧边栏", MenuCommand::ToggleSidebar, Check::Sidebar, false),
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

const HELP_MENU: &[MenuEntry] = &[item("关于 NextNote", None, MenuCommand::About)];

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
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _: &MouseDownEvent, _, cx| {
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
        .flex_col();

    for (index, entry) in kind.entries().iter().enumerate() {
        if entry.separator_before {
            panel = panel.child(gpui::div().h(px(1.)).my_1().mx_1().bg(rgb(theme.overlay)));
        }
        let checked = match entry.check {
            Check::None => false,
            Check::LineNumbers => settings.show_line_numbers,
            Check::Sidebar => root.sidebar_open,
            Check::Theme(mode) => settings.theme_mode == mode,
            Check::Eol(id) => root
                .active_editor()
                .is_some_and(|editor| editor.read(cx).eol().id() == id),
        };
        let command = entry.command;
        panel = panel.child(
            gpui::div()
                .id((kind.label(), index))
                .flex()
                .items_center()
                .gap(px(8.))
                .px_2()
                .py_1()
                .rounded(px(3.))
                .text_size(px(12.))
                .text_color(rgb(theme.fg))
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                        execute(root, command, window, cx)
                    }),
                )
                .child(
                    gpui::div()
                        .w(px(14.))
                        .text_color(rgb(theme.blue))
                        .child(if checked { "✓" } else { "" }),
                )
                .child(gpui::div().flex_1().child(entry.label))
                .child(
                    gpui::div()
                        .text_size(px(11.))
                        .text_color(rgb(theme.muted))
                        .child(shortcut_label(entry.shortcut)),
                ),
        );
    }
    Some(panel.into_any_element())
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
        MenuCommand::QuickOpen => crate::quick_open::open(root, window, cx),
        MenuCommand::Encoding => crate::encoding_picker::open(root, window, cx),
        MenuCommand::Save => root.save_active(cx),
        MenuCommand::SaveAs => {
            if let Some(id) = root.tabs.active_item().map(|tab| tab.id) {
                root.start_save_as(id, false, cx);
            }
        }
        MenuCommand::CloseTab => root.close_active(window, cx),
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
        MenuCommand::GoToLine => window.dispatch_action(Box::new(crate::GoToLine), cx),
        MenuCommand::GlobalSearch => window.dispatch_action(Box::new(crate::GlobalSearch), cx),
        MenuCommand::ToggleToolbox => window.dispatch_action(Box::new(crate::ToggleToolbox), cx),
        MenuCommand::Find => window.dispatch_action(Box::new(nn_ui::editor::Find), cx),
        MenuCommand::FindNext => window.dispatch_action(Box::new(nn_ui::editor::FindNext), cx),
        MenuCommand::FindPrev => window.dispatch_action(Box::new(nn_ui::editor::FindPrev), cx),
        MenuCommand::Replace => window.dispatch_action(Box::new(nn_ui::editor::Replace), cx),
        MenuCommand::ToggleSidebar => root.toggle_sidebar(window, cx),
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
        MenuCommand::ThemeSystem => root.set_theme_mode("system", cx),
        MenuCommand::ThemeLight => root.set_theme_mode("light", cx),
        MenuCommand::ThemeDark => root.set_theme_mode("dark", cx),
        MenuCommand::ZoomIn => root.zoom(1.0, cx),
        MenuCommand::ZoomOut => root.zoom(-1.0, cx),
        MenuCommand::About => {
            if let Some(editor) = root.active_editor() {
                editor.update(cx, |editor, cx| {
                    editor.set_status(
                        format!("NextNote {} · Rust + GPUI", env!("CARGO_PKG_VERSION")),
                        cx,
                    )
                });
            }
        }
    }
    cx.notify();
}

/// 快捷键显示：macOS 用 ⌘，其余平台 Ctrl。
pub(super) fn shortcut_label(shortcut: Option<&'static str>) -> String {
    let Some(shortcut) = shortcut else {
        return String::new();
    };
    if cfg!(target_os = "macos") {
        shortcut.replace("Ctrl+", "⌘")
    } else {
        shortcut.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
