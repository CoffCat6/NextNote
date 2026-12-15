//! 跨界面共用的视觉组件（单一实现，避免各面板各写一套数值）。

use gpui::{CursorStyle, Div, ElementId, FontWeight, Stateful, prelude::*, px, rgb};

use crate::theme::{self, Theme};

/// 菜单/面板里的 1px 分割线。
pub fn menu_separator(theme: Theme) -> Div {
    gpui::div().h(px(1.)).my_1().mx_1().bg(rgb(theme.overlay))
}

/// 关闭按钮 `×`（调用方自行挂 `on_mouse_down`）。
pub fn close_button(theme: Theme, id: impl Into<ElementId>) -> Stateful<Div> {
    gpui::div()
        .id(id)
        .px_2()
        .py(px(2.))
        .rounded(px(theme::RADIUS_ROW))
        .text_size(px(theme::FS_TITLE))
        .text_color(rgb(theme.muted))
        .cursor(CursorStyle::PointingHand)
        .hover(|style| style.bg(rgb(theme.body_bg)).text_color(rgb(theme.fg)))
        .child("×")
}

/// 统一空态 / 加载 / 错误块：居中图标 + 主句 + 引导句。
pub fn empty_state(
    theme: Theme,
    glyph: &'static str,
    glyph_color: u32,
    title: &'static str,
    hint: &'static str,
) -> Div {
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
                .text_size(px(theme::FS_HERO))
                .text_color(rgb(glyph_color))
                .child(glyph),
        )
        .child(
            gpui::div()
                .text_size(px(theme::FS_BODY))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(theme.fg))
                .child(title),
        )
        .child(
            gpui::div()
                .text_size(px(theme::FS_CAPTION))
                .text_color(rgb(theme.muted))
                .child(hint),
        )
}
