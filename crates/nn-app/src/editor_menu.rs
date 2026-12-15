//! 编辑区域右键菜单：复用菜单栏命令，浮层贴鼠标位置显示。
//!
//! 右键先把光标移到点击处（点在选区内则保留选区），然后打开本菜单。
//! 菜单项直接走 `menu_bar::MenuCommand`，与菜单栏 / 快捷键共用实现。

use gpui::{
    CursorStyle, MouseButton, MouseDownEvent, Pixels, Point, Window, point, prelude::*, px, rgb,
};

use crate::{Root, menu_bar};

const MENU_WIDTH: f32 = nn_ui::theme::MENU_W;
const ITEM_HEIGHT: f32 = 26.0;
const MENU_HEIGHT: f32 = 386.0;

pub(super) struct EditorMenuState {
    position: Point<Pixels>,
    has_selection: bool,
}

pub(super) fn open(
    root: &mut Root,
    position: Point<Pixels>,
    window: &mut Window,
    cx: &mut gpui::Context<Root>,
) {
    if root.editor_menu.is_some() {
        return;
    }
    let has_selection = root
        .active_editor()
        .is_some_and(|editor| editor.read(cx).has_selection());
    let viewport = window.viewport_size();
    let x = f32::from(position.x)
        .min(f32::from(viewport.width) - MENU_WIDTH - 4.)
        .max(4.);
    let y = f32::from(position.y)
        .min(f32::from(viewport.height) - MENU_HEIGHT - 4.)
        .max(4.);
    root.editor_menu = Some(EditorMenuState {
        position: point(px(x), px(y)),
        has_selection,
    });
    window.focus(&root.modal_focus);
    cx.notify();
}

pub(super) fn close(root: &mut Root, window: &mut Window, cx: &mut gpui::Context<Root>) {
    if root.editor_menu.take().is_none() {
        return;
    }
    root.focus_active(window, cx);
    cx.notify();
}

fn run(
    root: &mut Root,
    command: menu_bar::MenuCommand,
    window: &mut Window,
    cx: &mut gpui::Context<Root>,
) {
    root.editor_menu = None;
    root.focus_active(window, cx);
    menu_bar::execute(root, command, window, cx);
}

pub(super) fn render(root: &Root, cx: &mut gpui::Context<Root>) -> Option<gpui::AnyElement> {
    let state = root.editor_menu.as_ref()?;
    let theme = root.theme;
    let position = state.position;
    let _has_selection = state.has_selection;

    let mut card = gpui::div()
        .absolute()
        .left(position.x)
        .top(position.y)
        .w(px(MENU_WIDTH))
        .p_1()
        .rounded(px(6.))
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.overlay))
        .shadow_lg()
        .flex()
        .flex_col()
        .key_context("EditorMenu")
        .track_focus(&root.modal_focus)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
        );

    card = card.child(menu_item(
        theme,
        "editor-menu-undo",
        "撤销",
        Some("Ctrl+Z"),
        true,
        cx,
        |root, window, cx| run(root, menu_bar::MenuCommand::Undo, window, cx),
    ));
    card = card.child(menu_item(
        theme,
        "editor-menu-redo",
        "重做",
        Some("Ctrl+Y"),
        true,
        cx,
        |root, window, cx| run(root, menu_bar::MenuCommand::Redo, window, cx),
    ));
    card = card.child(separator(theme));
    card = card.child(menu_item(
        theme,
        "editor-menu-cut",
        "剪切",
        Some("Ctrl+X"),
        true,
        cx,
        |root, window, cx| run(root, menu_bar::MenuCommand::Cut, window, cx),
    ));
    card = card.child(menu_item(
        theme,
        "editor-menu-copy",
        "复制",
        Some("Ctrl+C"),
        true,
        cx,
        |root, window, cx| run(root, menu_bar::MenuCommand::Copy, window, cx),
    ));
    card = card.child(menu_item(
        theme,
        "editor-menu-paste",
        "粘贴",
        Some("Ctrl+V"),
        true,
        cx,
        |root, window, cx| run(root, menu_bar::MenuCommand::Paste, window, cx),
    ));
    card = card.child(menu_item(
        theme,
        "editor-menu-select-all",
        "全选",
        Some("Ctrl+A"),
        true,
        cx,
        |root, window, cx| run(root, menu_bar::MenuCommand::SelectAll, window, cx),
    ));
    card = card.child(separator(theme));
    card = card.child(menu_item(
        theme,
        "editor-menu-toggle-comment",
        "切换行注释",
        Some("Ctrl+/"),
        true,
        cx,
        |root, window, cx| run(root, menu_bar::MenuCommand::ToggleComment, window, cx),
    ));
    card = card.child(separator(theme));
    card = card.child(menu_item(
        theme,
        "editor-menu-find",
        "查找…",
        Some("Ctrl+F"),
        true,
        cx,
        |root, window, cx| run(root, menu_bar::MenuCommand::Find, window, cx),
    ));
    card = card.child(menu_item(
        theme,
        "editor-menu-goto-line",
        "跳转到行…",
        Some("Ctrl+G"),
        true,
        cx,
        |root, window, cx| run(root, menu_bar::MenuCommand::GoToLine, window, cx),
    ));
    card = card.child(separator(theme));
    card = card.child(menu_item(
        theme,
        "editor-menu-fold",
        "折叠当前区域",
        Some("Ctrl+Shift+["),
        true,
        cx,
        |root, window, cx| run(root, menu_bar::MenuCommand::Fold, window, cx),
    ));
    card = card.child(menu_item(
        theme,
        "editor-menu-unfold",
        "展开当前区域",
        Some("Ctrl+Shift+]"),
        true,
        cx,
        |root, window, cx| run(root, menu_bar::MenuCommand::Unfold, window, cx),
    ));

    Some(
        gpui::div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _: &MouseDownEvent, window, cx| close(root, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|root, _: &MouseDownEvent, window, cx| close(root, window, cx)),
            )
            .child(card)
            .into_any_element(),
    )
}

fn menu_item(
    theme: nn_ui::Theme,
    id: &'static str,
    label: &'static str,
    shortcut: Option<&'static str>,
    enabled: bool,
    cx: &mut gpui::Context<Root>,
    handler: impl Fn(&mut Root, &mut Window, &mut gpui::Context<Root>) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let mut item = gpui::div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .h(px(ITEM_HEIGHT))
        .px_2()
        .rounded(px(nn_ui::theme::RADIUS_ROW))
        .text_size(px(12.))
        .text_color(rgb(if enabled { theme.fg } else { theme.muted }))
        .child(label);
    if let Some(shortcut) = shortcut {
        item = item.child(
            gpui::div()
                .flex_1()
                .text_size(px(10.))
                .text_color(rgb(theme.muted))
                .child(menu_bar::shortcut_label(Some(shortcut))),
        );
    }
    if enabled {
        item.cursor(CursorStyle::PointingHand)
            .hover(|style| style.bg(rgb(theme.body_bg)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                    handler(root, window, cx);
                }),
            )
    } else {
        item
    }
}

fn separator(theme: nn_ui::Theme) -> gpui::Div {
    nn_ui::components::menu_separator(theme)
}
