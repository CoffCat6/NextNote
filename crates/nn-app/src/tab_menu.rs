//! 标签右键菜单：固定 / 取消固定、关闭。
//!
//! 与编辑区右键菜单同一套浮层模式（贴鼠标位置、点外部或 Esc 关闭），
//! 状态独立存在 `Root::tab_menu` 里，不与编辑区菜单争用。

use gpui::{
    ClipboardItem, CursorStyle, MouseButton, MouseDownEvent, Pixels, Point, Window, point,
    prelude::*, px, rgb,
};

use crate::Root;

const MENU_WIDTH: f32 = nn_ui::theme::MENU_W;
const ITEM_HEIGHT: f32 = 26.0;

pub(super) struct TabMenuState {
    /// 被右键的标签下标（打开菜单时确定，之后不变）。
    pub(super) index: usize,
    position: Point<Pixels>,
    pinned: bool,
}

pub(super) fn open(
    root: &mut Root,
    index: usize,
    position: Point<Pixels>,
    window: &mut Window,
    cx: &mut gpui::Context<Root>,
) {
    if root.tab_menu.is_some() || index >= root.tabs.len() {
        return;
    }
    let pinned = root.tabs.is_pinned(index);
    let menu_height = ITEM_HEIGHT * 7.0 + 8.0;
    let viewport = window.viewport_size();
    let x = f32::from(position.x)
        .min(f32::from(viewport.width) - MENU_WIDTH - 4.)
        .max(4.);
    let y = f32::from(position.y)
        .min(f32::from(viewport.height) - menu_height - 4.)
        .max(4.);
    root.tab_menu = Some(TabMenuState {
        index,
        position: point(px(x), px(y)),
        pinned,
    });
    window.focus(&root.modal_focus);
    cx.notify();
}

pub(super) fn close(root: &mut Root, window: &mut Window, cx: &mut gpui::Context<Root>) {
    if root.tab_menu.take().is_none() {
        return;
    }
    root.focus_active(window, cx);
    cx.notify();
}

fn toggle_pin(root: &mut Root, window: &mut Window, cx: &mut gpui::Context<Root>) {
    let Some(index) = root.tab_menu.as_ref().map(|state| state.index) else {
        return;
    };
    root.tab_menu = None;
    root.tabs.toggle_pinned(index);
    root.focus_active(window, cx);
    cx.notify();
}

fn close_tab(root: &mut Root, window: &mut Window, cx: &mut gpui::Context<Root>) {
    let Some(index) = root.tab_menu.as_ref().map(|state| state.index) else {
        return;
    };
    root.tab_menu = None;
    root.close_tab_at(index, window, cx);
}

fn close_others(root: &mut Root, window: &mut Window, cx: &mut gpui::Context<Root>) {
    let Some(index) = root.tab_menu.as_ref().map(|state| state.index) else {
        return;
    };
    root.tab_menu = None;
    let keep = root.tabs.get(index).map(|entry| entry.item.id);
    let ids: Vec<u64> = root.tabs.iter().map(|entry| entry.item.id).collect();
    for id in ids {
        if Some(id) != keep {
            root.close_tab_by_id(id, cx);
        }
    }
    root.focus_active(window, cx);
    cx.notify();
}

fn close_right(root: &mut Root, window: &mut Window, cx: &mut gpui::Context<Root>) {
    let Some(index) = root.tab_menu.as_ref().map(|state| state.index) else {
        return;
    };
    root.tab_menu = None;
    let ids: Vec<u64> = root
        .tabs
        .iter()
        .skip(index + 1)
        .map(|entry| entry.item.id)
        .collect();
    for id in ids {
        root.close_tab_by_id(id, cx);
    }
    root.focus_active(window, cx);
    cx.notify();
}

fn close_all(root: &mut Root, window: &mut Window, cx: &mut gpui::Context<Root>) {
    root.tab_menu = None;
    let ids: Vec<u64> = root.tabs.iter().map(|entry| entry.item.id).collect();
    for id in ids {
        root.close_tab_by_id(id, cx);
    }
    root.focus_active(window, cx);
    cx.notify();
}

fn close_saved(root: &mut Root, window: &mut Window, cx: &mut gpui::Context<Root>) {
    root.tab_menu = None;
    let ids: Vec<u64> = root
        .tabs
        .iter()
        .filter(|entry| !entry.item.editor.read(cx).is_dirty())
        .map(|entry| entry.item.id)
        .collect();
    for id in ids {
        root.close_tab_by_id(id, cx);
    }
    root.focus_active(window, cx);
    cx.notify();
}

fn copy_path(root: &mut Root, window: &mut Window, cx: &mut gpui::Context<Root>) {
    let Some(index) = root.tab_menu.as_ref().map(|state| state.index) else {
        return;
    };
    root.tab_menu = None;
    if let Some(path) = root
        .tabs
        .get(index)
        .and_then(|entry| entry.item.editor.read(cx).meta().path.clone())
    {
        cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
        if let Some(editor) = root.active_editor() {
            editor.update(cx, |editor, cx| editor.set_status("已复制路径", cx));
        }
    }
    root.focus_active(window, cx);
    cx.notify();
}

pub(super) fn render(root: &Root, cx: &mut gpui::Context<Root>) -> Option<gpui::AnyElement> {
    let state = root.tab_menu.as_ref()?;
    let theme = root.theme;
    let position = state.position;
    let pin_label = if state.pinned {
        "取消固定"
    } else {
        "固定标签"
    };

    let row = |label: &'static str, id: &'static str| {
        let mut item = gpui::div()
            .id(id)
            .flex()
            .items_center()
            .h(px(ITEM_HEIGHT))
            .px_2()
            .rounded(px(nn_ui::theme::RADIUS_ROW))
            .text_size(px(nn_ui::theme::FS_BODY))
            .text_color(rgb(theme.fg))
            .cursor(CursorStyle::PointingHand)
            .hover(|style| style.bg(rgb(theme.body_bg)))
            .child(label);
        item = item.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |root, _: &MouseDownEvent, window, cx| match id {
                "tab-menu-pin" => toggle_pin(root, window, cx),
                "tab-menu-close-others" => close_others(root, window, cx),
                "tab-menu-close-right" => close_right(root, window, cx),
                "tab-menu-close-saved" => close_saved(root, window, cx),
                "tab-menu-close-all" => close_all(root, window, cx),
                "tab-menu-copy-path" => copy_path(root, window, cx),
                _ => close_tab(root, window, cx),
            }),
        );
        item
    };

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
            .child(
                gpui::div()
                    .absolute()
                    .left(position.x)
                    .top(position.y)
                    .w(px(MENU_WIDTH))
                    .py_1()
                    .bg(rgb(theme.surface))
                    .border_1()
                    .border_color(rgb(theme.overlay))
                    .rounded(px(6.))
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, _| {})
                    .child(row(pin_label, "tab-menu-pin"))
                    .child(row("关闭其他标签", "tab-menu-close-others"))
                    .child(row("关闭右侧标签", "tab-menu-close-right"))
                    .child(row("关闭已保存标签", "tab-menu-close-saved"))
                    .child(row("全部关闭", "tab-menu-close-all"))
                    .child(row("复制路径", "tab-menu-copy-path"))
                    .child(row("关闭标签", "tab-menu-close")),
            )
            .into_any_element(),
    )
}
