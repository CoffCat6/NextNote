//! 编码选择面板：以指定编码重新加载，或只设置后续保存使用的编码。

use gpui::{MouseButton, MouseDownEvent, prelude::*, px, rgb, rgba};
use nextnote::storage::{self, FileStamp};
use nn_core::{EncodingId, TextDocument, detect_language, detect_line_ending, normalize_to_lf};

use crate::Root;

pub(super) struct EncodingPickerState {
    pub(super) tab_id: u64,
    pub(super) selected: usize,
    /// 最近一次操作失败的原因（如文件有未保存修改）。
    error: Option<String>,
}

impl EncodingPickerState {
    pub(super) fn new(tab_id: u64, selected: usize) -> Self {
        Self {
            tab_id,
            selected,
            error: None,
        }
    }
}

/// 当前编码在候选列表 `EncodingId::PICKER` 中的下标；不在列表内时回落到 0。
///
/// 注意候选列表用 `PICKER`（含「UTF-8 with BOM」）而非 `ALL`，两者下标并不通用，
/// 因此这里必须按 `PICKER` 定位，否则 UTF-8 BOM 会被误判为普通 UTF-8。
fn picker_position(current: EncodingId) -> usize {
    EncodingId::PICKER
        .iter()
        .position(|encoding| *encoding == current)
        .unwrap_or(0)
}

/// 把任意下标夹到候选列表的合法范围（列表为空时返回 0）。
fn clamp_selection(selected: usize) -> usize {
    selected.min(EncodingId::PICKER.len().saturating_sub(1))
}

pub(super) fn open(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    if root.recovery.is_some() || root.settings_open || root.encoding_picker.is_some() {
        return;
    }
    let Some(tab_id) = root.tabs.active_item().map(|tab| tab.id) else {
        return;
    };
    let Some(editor) = root.active_editor() else {
        return;
    };
    let current = editor.read(cx).encoding();
    let selected = picker_position(current);
    root.open_menu = None;
    root.quick_open = None;
    root.encoding_picker = Some(EncodingPickerState::new(tab_id, selected));
    window.focus(&root.modal_focus.clone());
    cx.notify();
}

pub(super) fn close(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    if root.encoding_picker.take().is_none() {
        return;
    }
    root.focus_active(window, cx);
    cx.notify();
}

impl Root {
    fn encoding_picker_select(&mut self, index: usize, cx: &mut gpui::Context<Self>) {
        let Some(state) = self.encoding_picker.as_mut() else {
            return;
        };
        if index < EncodingId::PICKER.len() {
            state.selected = index;
            state.error = None;
            cx.notify();
        }
    }
}

/// 执行所选操作；返回 true 表示面板已关闭。
pub(super) fn apply(root: &mut Root, reopen: bool, cx: &mut gpui::Context<Root>) -> bool {
    let Some(state) = root.encoding_picker.take() else {
        return false;
    };
    let encoding = EncodingId::PICKER[clamp_selection(state.selected)];
    let Some(index) = root.tab_index(state.tab_id) else {
        cx.notify();
        return true;
    };
    let editor = root.tabs.get(index).expect("刚校验过").item.editor.clone();

    if !reopen {
        editor.update(cx, |editor, cx| {
            editor.meta_mut().encoding = encoding;
            editor.set_status(
                format!("保存时使用 {}（下次保存生效）", encoding.label()),
                cx,
            );
        });
        cx.notify();
        return true;
    }

    let Some(path) = editor.read(cx).meta().path.clone() else {
        let mut state = EncodingPickerState::new(state.tab_id, state.selected);
        state.error = Some("未命名文档没有可重新读取的磁盘文件".into());
        root.encoding_picker = Some(state);
        cx.notify();
        return false;
    };
    if editor.read(cx).is_dirty() {
        let mut state = EncodingPickerState::new(state.tab_id, state.selected);
        state.error = Some("有未保存修改：请先保存或撤销，再切换编码".into());
        root.encoding_picker = Some(state);
        cx.notify();
        return false;
    }
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) => {
            let mut state = EncodingPickerState::new(state.tab_id, state.selected);
            state.error = Some(format!("读取文件失败：{err}"));
            root.encoding_picker = Some(state);
            cx.notify();
            return false;
        }
    };
    let decoded = nn_core::decode_with(&bytes, encoding);
    let eol = detect_line_ending(&decoded.text);
    let normalized = normalize_to_lf(&decoded.text);
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let language = detect_language(
        &file_name,
        &normalized.chars().take(4096).collect::<String>(),
    );
    let (line, col) = editor.read(cx).line_col();
    let scroll_line = editor.read(cx).scroll_line();
    let warning = decoded.had_errors.then(|| {
        format!(
            "按 {} 解码仍存在非法字节，可换一种编码再试",
            encoding.label()
        )
    });
    editor.update(cx, |editor, cx| {
        editor.reload(
            TextDocument::new(&normalized),
            nn_ui::DocumentMeta {
                path: Some(path.clone()),
                encoding,
                eol,
                language,
            },
            cx,
        );
        editor.restore_cursor(line.saturating_sub(1), col.saturating_sub(1), cx);
        editor.set_scroll_line(scroll_line, cx);
        match warning {
            Some(warning) => editor.set_status(warning, cx),
            None => editor.set_status(format!("已按 {} 重新加载", encoding.label()), cx),
        }
    });
    storage::clear_recovery_doc(state.tab_id);
    if let Some(entry) = root.tabs.get_mut(index) {
        entry.path = Some(path.clone());
        entry.item.stamp = FileStamp::read(&path);
    }
    cx.notify();
    true
}

pub(super) fn render(root: &Root, cx: &mut gpui::Context<Root>) -> Option<gpui::AnyElement> {
    let state = root.encoding_picker.as_ref()?;
    let theme = root.theme;
    let picked = root.tabs.iter().find(|entry| entry.item.id == state.tab_id);
    let current = picked.map(|entry| entry.item.editor.read(cx).encoding());
    let title = picked
        .and_then(|entry| entry.item.editor.read(cx).meta().path.clone())
        .and_then(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "未命名文档".to_string());

    let mut list = gpui::div().flex().flex_col().gap_1();
    for (index, encoding) in EncodingId::PICKER.iter().enumerate() {
        let selected = index == state.selected;
        let is_current = current == Some(*encoding);
        list = list.child(
            gpui::div()
                .id(("encoding-row", index))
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
                    cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                        root.encoding_picker_select(index, cx)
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
                        .child(encoding.picker_label()),
                ),
        );
    }

    let mut card = gpui::div()
        .w(px(440.))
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
                        .child(format!("文件编码 · {title}")),
                )
                .child(
                    gpui::div()
                        .id("encoding-close")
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
                .child("重新加载会按所选编码读取磁盘文件；未保存修改会丢失。"),
        )
        .child(list);
    if let Some(error) = &state.error {
        card = card.child(
            gpui::div()
                .text_size(px(11.))
                .text_color(rgb(theme.red))
                .child(error.clone()),
        );
    }
    card = card.child(
        gpui::div()
            .flex()
            .justify_end()
            .gap_2()
            .mt_1()
            .child(
                gpui::div()
                    .id("encoding-save-only")
                    .px_2()
                    .py_1()
                    .rounded(px(3.))
                    .border_1()
                    .border_color(rgb(theme.overlay))
                    .bg(rgb(theme.body_bg))
                    .text_size(px(11.))
                    .text_color(rgb(theme.fg))
                    .cursor(gpui::CursorStyle::PointingHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|root, _: &MouseDownEvent, window, cx| {
                            if apply(root, false, cx) {
                                root.sync_window_title(window, cx);
                                root.focus_active(window, cx);
                            }
                        }),
                    )
                    .child("仅设为保存编码"),
            )
            .child(
                gpui::div()
                    .id("encoding-reload")
                    .px_3()
                    .py_1()
                    .rounded(px(nn_ui::theme::RADIUS_ROW))
                    .border_1()
                    .border_color(rgb(theme.blue))
                    .bg(rgb(theme.blue))
                    .text_size(px(nn_ui::theme::FS_BODY))
                    .text_color(rgb(nn_ui::theme::on_accent(theme.blue)))
                    .cursor(gpui::CursorStyle::PointingHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|root, _: &MouseDownEvent, window, cx| {
                            if apply(root, true, cx) {
                                root.sync_window_title(window, cx);
                                root.focus_active(window, cx);
                            }
                        }),
                    )
                    .child("重新加载"),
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
    fn picker_position_maps_every_candidate_to_itself() {
        for (index, encoding) in EncodingId::PICKER.iter().enumerate() {
            assert_eq!(picker_position(*encoding), index);
        }
    }

    #[test]
    fn picker_position_distinguishes_utf8_from_utf8_bom() {
        // PICKER 含「UTF-8 with BOM」并排在其后；若误用 ALL 定位，BOM 会回落到 0。
        assert_eq!(picker_position(EncodingId::Utf8), 0);
        assert_eq!(picker_position(EncodingId::Utf8Bom), 1);
        assert_ne!(
            picker_position(EncodingId::Utf8),
            picker_position(EncodingId::Utf8Bom)
        );
    }

    #[test]
    fn clamp_selection_stays_within_bounds() {
        let last = EncodingId::PICKER.len() - 1;
        assert_eq!(clamp_selection(0), 0);
        assert_eq!(clamp_selection(1), 1);
        assert_eq!(clamp_selection(last), last);
        assert_eq!(clamp_selection(last + 1), last);
        assert_eq!(clamp_selection(usize::MAX), last);
    }
}
