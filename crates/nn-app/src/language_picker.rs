//! 语言模式选择面板（Change Language Mode）：从 46 种已注册语言中手动切换高亮。

use gpui::{AnyElement, MouseButton, MouseDownEvent, prelude::*, px, rgb, rgba};
use nn_core::LANGUAGES;

use crate::Root;

pub(super) struct LanguagePickerState {
    pub(super) tab_id: u64,
    pub(super) selected: usize,
}

pub(super) fn open(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    if root.recovery.is_some()
        || root.settings_open
        || root.encoding_picker.is_some()
        || root.language_picker.is_some()
    {
        return;
    }
    let Some(tab_id) = root.tabs.active_item().map(|tab| tab.id) else {
        return;
    };
    let Some(editor) = root.active_editor() else {
        return;
    };
    let current = editor.read(cx).meta().language.id;
    let selected = LANGUAGES
        .iter()
        .position(|language| language.id == current)
        .unwrap_or(0);
    root.open_menu = None;
    root.language_picker = Some(LanguagePickerState { tab_id, selected });
    window.focus(&root.modal_focus.clone());
    cx.notify();
}

pub(super) fn close(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    if root.language_picker.take().is_none() {
        return;
    }
    root.focus_active(window, cx);
    cx.notify();
}

impl Root {
    fn language_picker_select(&mut self, index: usize, cx: &mut gpui::Context<Self>) {
        if index < LANGUAGES.len()
            && let Some(state) = self.language_picker.as_mut()
        {
            state.selected = index;
            cx.notify();
        }
    }
}

/// 应用所选语言；返回 true 表示面板已关闭。
pub(super) fn apply(root: &mut Root, cx: &mut gpui::Context<Root>) -> bool {
    let Some(state) = root.language_picker.take() else {
        return false;
    };
    let language = &LANGUAGES[state.selected.min(LANGUAGES.len().saturating_sub(1))];
    if let Some(index) = root.tab_index(state.tab_id) {
        let editor = root.tabs.get(index).expect("刚校验过").item.editor.clone();
        editor.update(cx, |editor, cx| {
            editor.set_language(language, cx);
            editor.set_status(format!("语言模式：{}", language.name), cx);
        });
    }
    cx.notify();
    true
}

pub(super) fn render(root: &Root, cx: &mut gpui::Context<Root>) -> Option<AnyElement> {
    let state = root.language_picker.as_ref()?;
    let theme = root.theme;
    let current = root
        .tabs
        .iter()
        .find(|entry| entry.item.id == state.tab_id)
        .map(|entry| entry.item.editor.read(cx).meta().language.id);

    let mut list = gpui::div()
        .id("lang-list")
        .flex()
        .flex_col()
        .gap_1()
        .max_h(px(420.))
        .overflow_y_scroll();
    for (index, language) in LANGUAGES.iter().enumerate() {
        let selected = index == state.selected;
        let is_current = current == Some(language.id);
        list = list.child(
            gpui::div()
                .id(("lang-row", index))
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded(px(3.))
                .bg(rgb(if selected {
                    theme.body_bg
                } else {
                    theme.surface
                }))
                .text_size(px(12.))
                .cursor(gpui::CursorStyle::PointingHand)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                        root.language_picker_select(index, cx);
                        if apply(root, cx) {
                            root.sync_window_title(window, cx);
                            root.focus_active(window, cx);
                        }
                    }),
                )
                .child(
                    gpui::div()
                        .w(px(14.))
                        .text_color(rgb(theme.blue))
                        .child(if is_current { "✓" } else { "" }),
                )
                .child(
                    gpui::div()
                        .flex_1()
                        .text_color(rgb(if selected { theme.blue } else { theme.fg }))
                        .child(language.name),
                ),
        );
    }

    let card = gpui::div()
        .w(px(360.))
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
                .flex()
                .items_center()
                .justify_between()
                .child(
                    gpui::div()
                        .text_size(px(14.))
                        .text_color(rgb(theme.fg))
                        .child("语言模式"),
                )
                .child(
                    gpui::div()
                        .id("lang-close")
                        .px_2()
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
        .child(
            gpui::div()
                .text_size(px(11.))
                .text_color(rgb(theme.muted))
                .child("选择语言以切换语法高亮（不影响文件内容）。"),
        )
        .child(list);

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
