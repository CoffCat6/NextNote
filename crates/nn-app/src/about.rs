//! 「关于 NextNote」模态界面：应用标识、版本、能力速览、构建信息与快捷操作。

use gpui::{
    AnyElement, ClipboardItem, MouseButton, MouseDownEvent, Window, prelude::*, px, rgb, rgba,
};

use crate::Root;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const TAGLINE: &str = "本地优先、GPU 加速的多语言文本 / 代码编辑器";

const FEATURES: &[(&str, &str, &str)] = &[
    (
        "⌘",
        "语法高亮",
        "41 种语言（扩展名 / shebang / 魔法头判定）",
    ),
    ("中", "中文一等公民", "完整输入法，Wayland / X11 双路径"),
    ("⧉", "工作区", "多标签、分屏、大纲、面包屑、快速打开"),
    ("⑂", "Git", "暂存 / 提交 / 历史 / 分支 / stash / 冲突"),
    ("⌕", "搜索", "全局搜索、跨文件替换、命令面板"),
    ("⚒", "工具箱", "JSON / 正则 / 时间戳 / 哈希 / diff 等 12 项"),
    ("⤓", "本地优先", "原子保存、崩溃恢复、会话恢复"),
];

pub(super) fn open(root: &mut Root, window: &mut Window, cx: &mut gpui::Context<Root>) {
    if root.modal_open() {
        return;
    }
    root.open_menu = None;
    root.about_open = true;
    window.focus(&root.modal_focus.clone());
    cx.notify();
}

pub(super) fn close(root: &mut Root, window: &mut Window, cx: &mut gpui::Context<Root>) {
    if !root.about_open {
        return;
    }
    root.about_open = false;
    root.focus_active(window, cx);
    cx.notify();
}

fn version_line() -> String {
    format!(
        "NextNote v{VERSION} · Rust + GPUI · {} · MIT OR Apache-2.0",
        std::env::consts::OS
    )
}

pub(super) fn render(root: &Root, cx: &mut gpui::Context<Root>) -> Option<AnyElement> {
    if !root.about_open {
        return None;
    }
    let theme = root.theme;

    // 顶部：徽标 + 名称/版本 + 标语
    let badge = gpui::div()
        .flex_none()
        .size(px(56.))
        .rounded(px(nn_ui::theme::RADIUS_HERO))
        .bg(rgb(theme.body_bg))
        .border_1()
        .border_color(rgb(theme.blue))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(22.))
        .text_color(rgb(theme.blue))
        .child("NN");

    let heading = gpui::div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w(px(0.))
        .child(
            gpui::div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    gpui::div()
                        .text_size(px(20.))
                        .text_color(rgb(theme.fg))
                        .child("NextNote"),
                )
                .child(
                    gpui::div()
                        .px_2()
                        .py(px(1.))
                        .rounded(px(10.))
                        .bg(rgb(theme.body_bg))
                        .text_size(px(10.))
                        .text_color(rgb(theme.muted))
                        .child(format!("v{VERSION}")),
                ),
        )
        .child(
            gpui::div()
                .text_size(px(11.))
                .text_color(rgb(theme.muted))
                .child(TAGLINE),
        );

    // 能力列表（两列网格）
    let mut columns = gpui::div().flex().gap_3();
    for (marker, title, desc) in FEATURES {
        columns = columns.child(
            gpui::div()
                .flex()
                .items_start()
                .gap_1()
                .px_2()
                .py(px(2.))
                .child(
                    gpui::div()
                        .flex_none()
                        .w(px(16.))
                        .text_size(px(11.))
                        .text_color(rgb(theme.blue))
                        .child((*marker).to_string()),
                )
                .child(
                    gpui::div()
                        .flex()
                        .flex_col()
                        .min_w(px(0.))
                        .child(
                            gpui::div()
                                .text_size(px(11.))
                                .text_color(rgb(theme.fg))
                                .child((*title).to_string()),
                        )
                        .child(
                            gpui::div()
                                .text_size(px(10.))
                                .text_color(rgb(theme.muted))
                                .child((*desc).to_string()),
                        ),
                ),
        );
    }

    let info_row = |key: &'static str, value: String| {
        gpui::div()
            .flex()
            .items_center()
            .justify_between()
            .text_size(px(nn_ui::theme::FS_LABEL))
            .child(gpui::div().text_color(rgb(theme.muted)).child(key))
            .child(gpui::div().text_color(rgb(theme.fg)).child(value))
    };

    let secondary = |id: &'static str, label: &'static str| {
        gpui::div()
            .id(id)
            .px_2()
            .py_1()
            .rounded(px(nn_ui::theme::RADIUS_ROW))
            .border_1()
            .border_color(rgb(theme.overlay))
            .bg(rgb(theme.body_bg))
            .text_size(px(11.))
            .text_color(rgb(theme.fg))
            .cursor(gpui::CursorStyle::PointingHand)
            .hover(|style| style.bg(rgb(theme.surface)))
            .child(label)
    };

    let card = gpui::div()
        .id("about-card")
        .w(px(480.))
        .p_4()
        .rounded(px(nn_ui::theme::RADIUS_CARD))
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.overlay))
        .shadow_lg()
        .flex()
        .flex_col()
        .gap_3()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
        )
        .child(
            gpui::div()
                .flex()
                .items_center()
                .gap_3()
                .child(badge)
                .child(heading)
                .child(gpui::div().flex_1())
                .child(
                    gpui::div()
                        .id("about-close")
                        .px_2()
                        .text_size(px(14.))
                        .text_color(rgb(theme.muted))
                        .cursor(gpui::CursorStyle::PointingHand)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|root, _: &MouseDownEvent, window, cx| {
                                close(root, window, cx)
                            }),
                        )
                        .child("×"),
                ),
        )
        .child(gpui::div().h(px(1.)).bg(rgb(theme.overlay)))
        .child(
            gpui::div()
                .text_size(px(11.))
                .text_color(rgb(theme.muted))
                .child("能力速览"),
        )
        .child(columns)
        .child(gpui::div().h(px(1.)).bg(rgb(theme.overlay)))
        .child(info_row("构建", "Rust + GPUI（GPU 加速）".to_string()))
        .child(info_row("版本", format!("v{VERSION}")))
        .child(info_row("许可", "MIT OR Apache-2.0".to_string()))
        .child(info_row("平台", std::env::consts::OS.to_string()))
        .child(
            gpui::div()
                .flex()
                .items_center()
                .justify_end()
                .gap_2()
                .pt_1()
                .child(
                    secondary("about-copy-version", "复制版本信息").on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _: &MouseDownEvent, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(version_line()));
                        }),
                    ),
                )
                .child(secondary("about-log-dir", "打开日志目录").on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _: &MouseDownEvent, _, _| {
                        crate::logging::reveal();
                    }),
                ))
                .child(
                    gpui::div()
                        .id("about-done")
                        .px_3()
                        .py_1()
                        .rounded(px(nn_ui::theme::RADIUS_ROW))
                        .bg(rgb(theme.blue))
                        .text_size(px(12.))
                        .text_color(rgb(nn_ui::theme::on_accent(theme.blue)))
                        .cursor(gpui::CursorStyle::PointingHand)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|root, _: &MouseDownEvent, window, cx| {
                                close(root, window, cx)
                            }),
                        )
                        .child("关闭"),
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
    fn version_line_has_app_version_and_license() {
        let line = version_line();
        assert!(line.starts_with("NextNote v"));
        assert!(line.contains(VERSION));
        assert!(line.contains("Rust + GPUI"));
        assert!(line.contains("MIT OR Apache-2.0"));
    }

    #[test]
    fn feature_list_is_nonempty_and_well_formed() {
        assert!(FEATURES.len() >= 6);
        assert!(
            FEATURES
                .iter()
                .all(|(marker, title, desc)| !marker.is_empty()
                    && !title.is_empty()
                    && !desc.is_empty())
        );
    }
}
