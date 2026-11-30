//! 通用包裹原语与整行移动/复制命令。
//!
//! [`wrap_selection`] / [`wrap_or_insert_pair`] 是与具体标记无关的包裹
//! 原语（供 [`super::editing::SmartPairs`] 与上层快捷键复用）；
//! [`move_lines_up`] / [`move_lines_down`] / [`duplicate_lines`] 为纯行操作。

use nn_core::TextDocument;

use crate::history::{CommandKind, History, RopeEdit};
use crate::selection::Selection;

use super::editing::{delete_range, insert_text, replace_range};

/// 选区包裹/取消包裹：
/// 选区两侧紧邻相同前缀+后缀时剥掉（toggle），否则补上。
/// 塌缩光标不动作。跨行选区照包（合法性由调用方的标记语义决定）。
pub fn wrap_selection(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    prefix: &str,
    suffix: &str,
    now: std::time::Instant,
) {
    let range = sel.range();
    if range.is_empty() {
        return;
    }
    let inner = doc.text_slice(range.clone());

    // toggle 检测：选区两侧紧邻标记（包裹后选区只含内容）
    let before_start = range.start.saturating_sub(prefix.len());
    let before = doc.text_slice(before_start..range.start);
    let after_end = (range.end + suffix.len()).min(doc.len_bytes());
    let after = doc.text_slice(range.end..after_end);
    let already_wrapped = before == prefix && after == suffix;

    if already_wrapped {
        // 取消：整段（标记+内容+标记）替换为内容
        let inner_len = inner.len();
        let removed = doc.delete(before_start..after_end);
        doc.insert(before_start, &inner);
        history.record_batch(
            vec![
                RopeEdit::Delete {
                    range: before_start..after_end,
                    text: removed,
                },
                RopeEdit::Insert {
                    at: before_start,
                    text: inner,
                },
            ],
            CommandKind::Input,
            now,
        );
        *sel = Selection {
            anchor: before_start,
            head: before_start + inner_len,
        };
    } else {
        let wrapped = format!("{prefix}{inner}{suffix}");
        let removed = doc.delete(range.clone());
        doc.insert(range.start, &wrapped);
        let wrapped_len = wrapped.len();
        history.record_batch(
            vec![
                RopeEdit::Delete {
                    range: range.clone(),
                    text: removed,
                },
                RopeEdit::Insert {
                    at: range.start,
                    text: wrapped,
                },
            ],
            CommandKind::Input,
            now,
        );
        // 选中包裹后的内容本身（再按一次即取消）
        *sel = Selection {
            anchor: range.start + prefix.len(),
            head: range.start + wrapped_len - suffix.len(),
        };
    }
}

/// 智能包裹或成对插入：
/// * 选区非空：与 [`wrap_selection`] 一致（包裹或剥离标记）；
/// * 光标塌缩：若两侧紧邻空标记对则移除，否则插入 `prefix + suffix` 并将光标置于中间。
pub fn wrap_or_insert_pair(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    prefix: &str,
    suffix: &str,
    now: std::time::Instant,
) {
    if !sel.is_empty() {
        wrap_selection(doc, sel, history, prefix, suffix, now);
        return;
    }
    let pos = sel.head.min(doc.len_bytes());
    let before_start = pos.saturating_sub(prefix.len());
    let after_end = (pos + suffix.len()).min(doc.len_bytes());
    if pos >= prefix.len()
        && after_end - pos == suffix.len()
        && doc.text_slice(before_start..pos) == prefix
        && doc.text_slice(pos..after_end) == suffix
    {
        delete_range(doc, sel, history, before_start..after_end, now);
        return;
    }
    let pair = format!("{prefix}{suffix}");
    insert_text(doc, sel, history, &pair, now);
    *sel = Selection::collapsed(pos + prefix.len());
}

/// 选区覆盖的行区间（末列恰在行首时不吞并下一行）。
fn line_span_for_selection(doc: &TextDocument, sel: &Selection) -> (usize, usize) {
    let range = sel.range();
    let start_line = doc.line_of(range.start.min(doc.len_bytes()));
    let mut end_line = doc.line_of(range.end.min(doc.len_bytes()));
    if !range.is_empty() && end_line > start_line && range.end == doc.line_start(end_line) {
        end_line -= 1;
    }
    (start_line, end_line)
}

/// 将选区所在行整体上移一行（`Alt+Up`，单事务可撤销）。
pub fn move_lines_up(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let (start_line, end_line) = line_span_for_selection(doc, sel);
    if start_line == 0 {
        return false;
    }
    let prev_ls = doc.line_start(start_line - 1);
    let prev_le = doc.line_end(start_line - 1);
    let cur_ls = doc.line_start(start_line);
    let cur_le = doc.line_end(end_line);
    let prev_text = doc.text_slice(prev_ls..prev_le);
    let cur_text = doc.text_slice(cur_ls..cur_le);
    let shift = prev_text.len() + 1;
    let swapped = format!("{cur_text}\n{prev_text}");
    let full_range = prev_ls..cur_le;
    let old_anchor = sel.anchor;
    let old_head = sel.head;
    replace_range(doc, sel, history, full_range, &swapped, now);
    sel.anchor = old_anchor.saturating_sub(shift);
    sel.head = old_head.saturating_sub(shift);
    true
}

/// 将选区所在行整体下移一行（`Alt+Down`，单事务可撤销）。
pub fn move_lines_down(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let (start_line, end_line) = line_span_for_selection(doc, sel);
    if end_line + 1 >= doc.line_count() {
        return false;
    }
    let cur_ls = doc.line_start(start_line);
    let cur_le = doc.line_end(end_line);
    let next_ls = doc.line_start(end_line + 1);
    let next_le = doc.line_end(end_line + 1);
    let cur_text = doc.text_slice(cur_ls..cur_le);
    let next_text = doc.text_slice(next_ls..next_le);
    let shift = next_text.len() + 1;
    let swapped = format!("{next_text}\n{cur_text}");
    let full_range = cur_ls..next_le;
    let old_anchor = sel.anchor;
    let old_head = sel.head;
    replace_range(doc, sel, history, full_range, &swapped, now);
    sel.anchor = (old_anchor + shift).min(doc.len_bytes());
    sel.head = (old_head + shift).min(doc.len_bytes());
    true
}

/// 向下复制选区所在行（`Ctrl+D`，单事务可撤销）。
pub fn duplicate_lines(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) {
    let (start_line, end_line) = line_span_for_selection(doc, sel);
    let ls = doc.line_start(start_line);
    let le = doc.line_end(end_line);
    let block_text = doc.text_slice(ls..le);
    let shift = block_text.len() + 1;
    let insert_str = format!("\n{block_text}");
    let old_anchor = sel.anchor;
    let old_head = sel.head;
    let mut temp_sel = Selection::collapsed(le);
    insert_text(doc, &mut temp_sel, history, &insert_str, now);
    sel.anchor = (old_anchor + shift).min(doc.len_bytes());
    sel.head = (old_head + shift).min(doc.len_bytes());
}
