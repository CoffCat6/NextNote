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
/// 菜单与视口边缘保留的最小空隙。
const MENU_MARGIN: f32 = 4.0;

pub(super) struct EditorMenuState {
    position: Point<Pixels>,
}

/// 把菜单左上角钳进视口：贴鼠标显示，但不越过右 / 下边缘。
///
/// 视口比菜单还小时钳制会算出负数，此时 min 在前、max 在后，
/// 起点退回左上边距，保证菜单可见。抽成纯函数便于单测。
fn clamp_menu_pos(
    position: Point<Pixels>,
    viewport_width: f32,
    viewport_height: f32,
) -> (f32, f32) {
    let x = f32::from(position.x)
        .min(viewport_width - MENU_WIDTH - MENU_MARGIN)
        .max(MENU_MARGIN);
    let y = f32::from(position.y)
        .min(viewport_height - MENU_HEIGHT - MENU_MARGIN)
        .max(MENU_MARGIN);
    (x, y)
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
    let viewport = window.viewport_size();
    let (x, y) = clamp_menu_pos(
        position,
        f32::from(viewport.width),
        f32::from(viewport.height),
    );
    root.editor_menu = Some(EditorMenuState {
        position: point(px(x), px(y)),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_keeps_menu_inside_viewport() {
        // 视口足够大：菜单左上角就在鼠标处。
        let (x, y) = clamp_menu_pos(point(px(100.), px(80.)), 1000., 800.);
        assert_eq!((x, y), (100., 80.));

        // 贴近右下角：右 / 下边缘各留 4px 空隙。
        let (x, y) = clamp_menu_pos(point(px(990.), px(790.)), 1000., 800.);
        assert_eq!(x, 1000. - MENU_WIDTH - MENU_MARGIN);
        assert_eq!(y, 800. - MENU_HEIGHT - MENU_MARGIN);

        // 鼠标在窗口外（负坐标）：回到左上 4px 边距。
        let (x, y) = clamp_menu_pos(point(px(-50.), px(-50.)), 1000., 800.);
        assert_eq!((x, y), (MENU_MARGIN, MENU_MARGIN));

        // 视口比菜单还小：仍落在左上边距内，不会算出负坐标。
        let (x, y) = clamp_menu_pos(point(px(20.), px(20.)), 100., 100.);
        assert_eq!((x, y), (MENU_MARGIN, MENU_MARGIN));
    }
}
