//! 键位速查页（帮助菜单）：按分组列出常用快捷键，只读展示。

use gpui::{
    AnyElement, MouseButton, MouseDownEvent, ScrollHandle, Window, prelude::*, px, relative, rgb,
    rgba,
};

use crate::{Root, menu_bar};

const GROUPS: &[(&str, &[(&str, &str)])] = &[
    (
        "文件",
        &[
            ("Ctrl+N", "新建"),
            ("Ctrl+O", "打开"),
            ("Ctrl+S", "保存"),
            ("Ctrl+Alt+S", "全部保存"),
            ("Ctrl+Shift+S", "另存为"),
            ("Ctrl+P", "快速打开"),
            ("Ctrl+W", "关闭标签"),
            ("Ctrl+Alt+T", "重开已关闭标签"),
            ("Ctrl+Q", "退出"),
        ],
    ),
    (
        "导航",
        &[
            ("Ctrl+Shift+P", "命令面板"),
            ("Ctrl+T", "跳转到符号"),
            ("Ctrl+G", "跳转行"),
            ("Ctrl+Shift+F", "全局搜索"),
            ("Ctrl+Shift+O", "大纲"),
            ("Ctrl+B", "侧边栏"),
            ("Ctrl+Shift+G", "Git 面板"),
            ("Ctrl+Alt+←/→", "导航历史 后退/前进"),
        ],
    ),
    (
        "编辑",
        &[
            ("Ctrl+Z", "撤销"),
            ("Ctrl+Y", "重做"),
            ("Ctrl+D", "选中下一个相同词"),
            ("Ctrl+Shift+L", "选中全部相同词"),
            ("Ctrl+/", "切换行注释"),
            ("Ctrl+Shift+/", "切换块注释"),
            ("Ctrl+Shift+M", "跳转到配对括号"),
            ("Ctrl+Shift+K", "删除行"),
            ("Ctrl+J", "合并行"),
            ("Ctrl+K / Ctrl+U", "删除到行尾 / 行首"),
            ("Ctrl+Enter / Ctrl+Shift+Enter", "下方 / 上方插入空行"),
            ("Ctrl+Backspace/Delete", "按词删除"),
            ("Ctrl+Shift+[ / ]", "折叠 / 展开"),
            ("Ctrl+Space", "词补全"),
            ("Tab", "片段展开 / 缩进"),
            ("Ctrl+Alt+↑/↓", "增加光标"),
            ("Ctrl+Alt+1 / 2", "冲突接受 ours / theirs"),
        ],
    ),
    (
        "视图",
        &[
            ("Ctrl+\\", "左右分屏"),
            ("Ctrl+Shift+\\", "上下分屏"),
            ("Ctrl+1 / 2", "切换窗格焦点"),
            ("Ctrl+Shift+X", "交换窗格"),
            ("Ctrl+= / Ctrl+-", "放大 / 缩小"),
            ("Ctrl+0", "重置缩放"),
            ("Alt+Z", "切换自动换行"),
            ("F11", "全屏"),
            ("F12", "Zen 模式"),
            ("Ctrl+,", "设置"),
        ],
    ),
    (
        "查找 / 书签",
        &[
            ("Ctrl+F", "查找"),
            ("F3 / Shift+F3", "下一个 / 上一个匹配"),
            ("Ctrl+F2", "切换书签"),
            ("F2 / Shift+F2", "下一个 / 上一个书签"),
        ],
    ),
];

/// 速查页的键位标签：与菜单栏共用平台化展示（macOS 显示 ⌘）。
fn key_label(keys: &str) -> String {
    menu_bar::shortcut_label(Some(keys))
}

pub(super) fn open(root: &mut Root, window: &mut Window, cx: &mut gpui::Context<Root>) {
    if root.modal_open() {
        return;
    }
    root.open_menu = None;
    root.keyrefs_open = true;
    root.keyrefs_scroll = ScrollHandle::new();
    window.focus(&root.modal_focus.clone());
    cx.notify();
}

pub(super) fn close(root: &mut Root, window: &mut Window, cx: &mut gpui::Context<Root>) {
    if !root.keyrefs_open {
        return;
    }
    root.keyrefs_open = false;
    root.focus_active(window, cx);
    cx.notify();
}

pub(super) fn render(root: &Root, cx: &mut gpui::Context<Root>) -> Option<AnyElement> {
    if !root.keyrefs_open {
        return None;
    }
    let theme = root.theme;
    let mut body = gpui::div()
        .id("keyrefs-list")
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .gap_2()
        .overflow_y_scroll()
        .track_scroll(&root.keyrefs_scroll);
    for (group, items) in GROUPS {
        body = body.child(
            gpui::div()
                .text_size(px(nn_ui::theme::FS_LABEL))
                .text_color(rgb(theme.blue))
                .child((*group).to_string()),
        );
        for (keys, desc) in items.iter() {
            body = body.child(
                gpui::div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_3()
                    .py_1()
                    .rounded(px(nn_ui::theme::RADIUS_ROW))
                    .hover(|style| style.bg(rgb(theme.body_bg)))
                    .text_size(px(11.))
                    .text_color(rgb(theme.fg))
                    .child((*desc).to_string())
                    .child(
                        gpui::div()
                            .text_color(rgb(theme.muted))
                            .child(key_label(keys)),
                    ),
            );
        }
    }

    let card = gpui::div()
        .w(px(560.))
        .h(relative(0.85))
        .p_4()
        .rounded(px(nn_ui::theme::RADIUS_CARD))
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
                .flex()
                .items_center()
                .justify_between()
                .child(
                    gpui::div()
                        .text_size(px(14.))
                        .text_color(rgb(theme.fg))
                        .child("键位速查"),
                )
                .child(
                    nn_ui::components::close_button(theme, "keyrefs-close").on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|root, _: &MouseDownEvent, window, cx| close(root, window, cx)),
                    ),
                ),
        )
        .child(body);

    Some(
        gpui::div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(theme.modal_backdrop))
            .track_focus(&root.modal_focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _: &MouseDownEvent, window, cx| close(root, window, cx)),
            )
            .child(card)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_labels_follow_platform() {
        let label = key_label("Ctrl+S");
        if cfg!(target_os = "macos") {
            assert_eq!(label, "⌘S");
        } else {
            assert_eq!(label, "Ctrl+S");
        }
        // 组合键里的每个 Ctrl+ 都要替换（"Ctrl+K / Ctrl+U" → "⌘K / ⌘U"）。
        let combo = key_label("Ctrl+K / Ctrl+U");
        if cfg!(target_os = "macos") {
            assert_eq!(combo, "⌘K / ⌘U");
        }
    }

    /// 编辑器新增的键位必须出现在速查页里，避免「加了功能但查不到键」。
    #[test]
    fn groups_cover_new_editing_shortcuts() {
        let all: String = GROUPS
            .iter()
            .flat_map(|(_, items)| items.iter().map(|(keys, _)| *keys))
            .collect::<Vec<_>>()
            .join("\n");
        for expected in [
            "Ctrl+Shift+/",
            "Ctrl+Shift+M",
            "Ctrl+J",
            "Ctrl+K",
            "Ctrl+U",
            "Ctrl+Enter",
            "Ctrl+Shift+Enter",
        ] {
            assert!(all.contains(expected), "速查页缺少 {expected}");
        }
    }
}
