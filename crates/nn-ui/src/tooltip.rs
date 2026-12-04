//! 通用悬浮提示（tooltip）组件。
//!
//! GPUI 的 `div().tooltip(|window, cx| -> AnyView)` 要求返回一个**实体视图**，
//! 不能直接塞字符串。这里提供一个最小实现：深色小方块 + 单行文字，
//! 用 `simple_tooltip("文件")` 拿到可直接塞进 `.tooltip()` 的闭包。
//!
//! 样式取主题的 `surface` / `fg`，与菜单、弹层保持一致观感。

use gpui::{AnyView, App, SharedString, Window, div, prelude::*, px, rgb};

use crate::theme::Theme;

/// 一条提示的视图（只负责显示，不处理交互）。
struct TooltipView {
    text: SharedString,
    theme: Theme,
}

impl gpui::Render for TooltipView {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded(px(4.))
            .bg(rgb(self.theme.surface))
            .border_1()
            .border_color(rgb(self.theme.overlay))
            .text_size(px(11.))
            .text_color(rgb(self.theme.fg))
            .whitespace_nowrap()
            .child(self.text.clone())
    }
}

/// 构造一个提示闭包，可直接传给 `.tooltip(...)`。
///
/// ```ignore
/// div().tooltip(simple_tooltip("文件", theme))
/// ```
pub fn simple_tooltip(
    text: impl Into<SharedString>,
    theme: Theme,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| {
        let text = text.clone();
        cx.new(|_| TooltipView { text, theme }).into()
    }
}
