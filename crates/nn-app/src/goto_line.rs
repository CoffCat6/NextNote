//! 跳转到行（`Ctrl+G`）：输入 1 起行号，回车定位。
//!
//! 复用 `nn_ui::TextInput`；键位只在 `GoToLine` 上下文生效，
//! 不影响编辑器与查找栏。

use gpui::{
    CursorStyle, Entity, Focusable, MouseButton, MouseDownEvent, Subscription, prelude::*, px, rgb,
    rgba,
};
use nn_ui::text_input::{TextInput, TextInputChanged};

use crate::Root;

pub(super) struct GoToLineState {
    input: Entity<TextInput>,
    error: bool,
    _subscription: Subscription,
}

pub(super) fn open(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    if root.modal_open() || root.goto_line.is_some() {
        return;
    }
    let theme = root.theme;
    let line = root
        .active_editor()
        .map(|editor| editor.read(cx).line_col().0)
        .unwrap_or(1);
    let input = cx.new(|cx| {
        let mut input = TextInput::new_compact("行号，如 42", cx);
        input.set_theme(theme, cx);
        input.set_content(line.to_string(), cx);
        input
    });
    let subscription = cx.subscribe(&input, |root: &mut Root, _, _: &TextInputChanged, cx| {
        if let Some(state) = root.goto_line.as_mut()
            && state.error
        {
            state.error = false;
            cx.notify();
        }
    });
    let focus = input.read(cx).focus_handle(cx);
    window.focus(&focus);
    root.open_menu = None;
    root.goto_line = Some(GoToLineState {
        input,
        error: false,
        _subscription: subscription,
    });
    cx.notify();
}

pub(super) fn close(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    if root.goto_line.take().is_none() {
        return;
    }
    root.focus_active(window, cx);
    cx.notify();
}

pub(super) fn accept(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    let Some(input) = root.goto_line.as_ref().map(|state| state.input.clone()) else {
        return;
    };
    let text = input.read(cx).content();
    let Ok(line) = text.trim().parse::<usize>() else {
        set_error(root, cx);
        return;
    };
    if line == 0 {
        set_error(root, cx);
        return;
    }
    let count = root
        .active_editor()
        .map(|editor| editor.read(cx).line_count())
        .unwrap_or(0);
    if count == 0 {
        close(root, window, cx);
        return;
    }
    let line = line.min(count);
    root.goto_line = None;
    if let Some(editor) = root.active_editor() {
        editor.update(cx, |editor, cx| {
            editor.restore_cursor(line - 1, 0, cx);
            editor.set_status(format!("已跳转到第 {line} 行"), cx);
        });
    }
    root.focus_active(window, cx);
    cx.notify();
}

fn set_error(root: &mut Root, cx: &mut gpui::Context<Root>) {
    if let Some(state) = root.goto_line.as_mut() {
        state.error = true;
        cx.notify();
    }
}

pub(super) fn render(root: &Root, cx: &mut gpui::Context<Root>) -> Option<gpui::AnyElement> {
    let state = root.goto_line.as_ref()?;
    let theme = root.theme;
    let hint = if state.error {
        gpui::div()
            .text_size(px(11.))
            .text_color(rgb(theme.red))
            .child("请输入大于 0 的整数行号")
    } else {
        gpui::div()
            .text_size(px(10.))
            .text_color(rgb(theme.muted))
            .child("Enter 跳转 · Esc 关闭")
    };
    let card = gpui::div()
        .id("goto-line")
        .key_context("GoToLine")
        .w(px(340.))
        .p_4()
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
                .child("跳转到行"),
        )
        .child(state.input.clone())
        .child(hint)
        .child(
            gpui::div().flex().justify_end().child(
                gpui::div()
                    .id("goto-line-confirm")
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
                            accept(root, window, cx);
                        }),
                    )
                    .child("跳转"),
            ),
        );

    Some(
        gpui::div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_start()
            .justify_center()
            .pt(px(120.))
            .bg(rgba(theme.modal_backdrop))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _: &MouseDownEvent, window, cx| close(root, window, cx)),
            )
            .child(card)
            .into_any_element(),
    )
}
