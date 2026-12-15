//! 输入法协议（EntityInputHandler）：UTF-16 ↔ UTF-8 偏移转换、组词
//! （marked range）管理、候选框定位。
//!
//! 坐标域：GPUI 协议用全文域 UTF-16 码元偏移；编辑器内部用全局 UTF-8
//! 字节偏移。转换必须**不拷贝全文**（大文件下每次击键拷贝 1MB+ 是不可接
//! 受的），这里按行推进：先定位目标行，再在行内换算。
//!
//! 文本变更一律走 nn-engine（`replace_range`），保证撤销栈完整。

use std::ops::Range;

use gpui::{Bounds, EntityInputHandler, UTF16Selection, Window, point, px};
use nn_core::TextDocument;
use nn_engine::commands;

use super::CodeEditor;

/// 字节偏移 → 所在行的 (行号, 行首字节偏移)。
fn line_of_offset(doc: &TextDocument, offset: usize) -> (usize, usize) {
    let line = doc.line_of(offset.min(doc.len_bytes()));
    (line, doc.line_start(line))
}

impl CodeEditor {
    /// UTF-8 字节偏移 → UTF-16 码元偏移（按行累加，不拷贝全文）。
    pub(crate) fn offset_to_utf16(&self, offset: usize) -> usize {
        let offset = offset.min(self.doc.len_bytes());
        let (line, line_start) = line_of_offset(&self.doc, offset);
        // 行首之前：按行尾换行符折算（LF = 1 码元；内存模型恒 LF）
        let mut utf16 = 0usize;
        for l in 0..line {
            let ls = self.doc.line_start(l);
            let le = self.doc.line_end(l);
            let text = self.doc.text_slice(ls..le);
            utf16 += text.chars().map(char::len_utf16).sum::<usize>();
            // 行尾换行符（末行可能没有）
            if le < self.doc.len_bytes() {
                utf16 += 1;
            }
        }
        let tail = self.doc.text_slice(line_start..offset);
        utf16 + tail.chars().map(char::len_utf16).sum::<usize>()
    }

    /// UTF-16 码元偏移 → UTF-8 字节偏移（按行推进，不拷贝全文）。
    /// 落在代理对中间时规整到该字符起始。
    pub(crate) fn offset_from_utf16(&self, mut remaining: usize) -> usize {
        let len = self.doc.len_bytes();
        for line in 0..self.doc.line_count() {
            let ls = self.doc.line_start(line);
            let le = self.doc.line_end(line);
            let text = self.doc.text_slice(ls..le);
            let mut bytes = 0usize;
            for ch in text.chars() {
                let units = ch.len_utf16();
                if remaining < units {
                    return ls + bytes; // 落在字符（可能是代理对）内部：取字符起点
                }
                remaining -= units;
                bytes += ch.len_utf8();
            }
            if remaining == 0 {
                return le;
            }
            // 跨过行尾换行符（LF = 1 码元）；末行之后没有换行符
            if le >= len {
                return len;
            }
            remaining -= 1;
        }
        len
    }

    /// 向上取整到字符边界（防御过期偏移）。
    fn floor_char_boundary(doc: &nn_core::TextDocument, offset: usize) -> usize {
        let len = doc.len_bytes();
        let mut offset = offset.min(len);
        while offset > 0 && !doc.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    }

    /// 在片段内把 UTF-16 码元偏移换算为 UTF-8 字节偏移（不越界）。
    fn utf16_to_utf8_within(text: &str, utf16: usize) -> usize {
        let mut units = 0usize;
        let mut bytes = 0usize;
        for ch in text.chars() {
            if units >= utf16 {
                break;
            }
            units += ch.len_utf16();
            bytes += ch.len_utf8();
        }
        bytes
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range.start)..self.offset_from_utf16(range.end)
    }
}

impl EntityInputHandler for CodeEditor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut gpui::Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        adjusted_range.replace(self.range_to_utf16(&range));
        // 协议要求返回的字符串长度与请求的 UTF-16 范围严格一致
        Some(self.doc.text_slice(range))
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut gpui::Context<Self>,
    ) -> Option<UTF16Selection> {
        let range = self.sel.range();
        Some(UTF16Selection {
            range: self.range_to_utf16(&range),
            reversed: self.sel.is_reversed(),
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut gpui::Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut gpui::Context<Self>) {
        self.marked_range = None;
    }

    /// 已提交文本（普通击键 / IME 上屏 / 粘贴经输入法）。
    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or_else(|| self.sel.range());
        let now = self.now();
        let pairs = self.pairs.clone();
        // 有组词范围时的提交：用组词起点而不是协议给的 range（协议偏移可能是
        // 相对新文本的，不能直接当全文域用）；提交后必须清组词范围，
        // 否则下一次输入会在残留位置上插入。
        let had_mark = self.marked_range.is_some();
        let commit_range = self.marked_range.clone().unwrap_or(range);
        // 只在"无组词、单字符"时走智能配对（自动补括号 / 包裹选区）；
        // 其余（组词提交、粘贴、整段上屏）走普通替换。
        // 智能配对本身按**每个光标自己的选区**处理（空选区自动补全、非空选区包裹），
        // 因此多光标（Ctrl+D / Alt 多光标）可各自配对 / 包裹。
        let smart = !had_mark && new_text.chars().count() == 1;
        let multi_cursor = !self.extra_cursors.is_empty();
        let unit = self.indent_unit();
        self.edit_all(cx, |doc, sel, history| {
            if smart {
                // 输入 `}` 且光标前全是空白：先反缩进一层（跟随文件缩进风格）。
                if new_text == "}" {
                    commands::dedent_on_close_brace(doc, sel, history, &unit, now);
                }
                commands::insert_smart_text(doc, sel, history, &pairs, new_text, now);
            } else {
                let range = if had_mark || !multi_cursor {
                    commit_range.clone()
                } else {
                    sel.range()
                };
                commands::replace_range(doc, sel, history, range, new_text, now);
            }
        });
        self.marked_range = None;
        window.invalidate_character_coordinates();
        cx.notify();
    }

    /// IME 组词（未上屏的预编辑文本）。
    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or_else(|| self.sel.range());
        let now = self.now();
        // 组词文本作为独立事务记录，提交时由 replace_text_in_range 覆盖。
        // 记下实际插入位置：选区/组词范围可能被引擎钳制过，不能再用 range.start
        // 推算（否则 marked_range 会指向错误位置，模板里后续替换越界）。
        let insert_at = range.start;
        self.edit(cx, |doc, sel, history| {
            commands::replace_range(doc, sel, history, range.clone(), new_text, now);
        });
        // edit() 会把光标放在插入末尾；组词范围即以插入起点为基准
        let insert_start = Self::floor_char_boundary(&self.doc, insert_at);
        self.marked_range = if new_text.is_empty() {
            None
        } else {
            Some(insert_start..(insert_start + new_text.len()).min(self.doc.len_bytes()))
        };
        // gpui 的 new_selected_range 是**相对新文本**的 UTF-16 偏移（不是全文域）。
        // 之前的实现按全文域解释，在大文档/中文组词时会算出越界偏移。
        if let Some(selected) = new_selected_range_utf16 {
            let base = self.marked_range.as_ref().map_or(insert_start, |r| r.start);
            let head = base + Self::utf16_to_utf8_within(new_text, selected.start);
            let head = head.min(self.doc.len_bytes());
            self.sel.anchor = head;
            self.sel.head = head;
        }
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<gpui::Pixels>,
        _window: &mut Window,
        _cx: &mut gpui::Context<Self>,
    ) -> Option<Bounds<gpui::Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        let start = range.start.min(self.doc.len_bytes());
        let end = range.end.max(start).min(self.doc.len_bytes());
        let start_line = self.doc.line_of(start);
        let layout = self.layout.borrow().clone()?;
        let entry = layout.iter().find(|e| e.line == start_line)?;
        let ls = entry.start;
        let local_start = start.saturating_sub(ls);
        let row = entry.row_for_offset(local_start);
        let x0 = entry.x_for_offset(local_start, row, self.line_height);
        let local_end = end.saturating_sub(ls);
        let end_row = entry.row_for_offset(local_end);
        let x1 = if self.doc.line_of(end) == start_line && end_row == row {
            entry.x_for_offset(local_end, row, self.line_height)
        } else {
            // 组词跨视觉行 / 跨逻辑行：候选框贴在本行第一段末尾
            entry.row_width(row, self.line_height)
        };
        let y = entry.origin.y + px(row as f32 * self.line_height);
        let height = px(self.line_height);
        Some(Bounds::from_corners(
            point(entry.origin.x + x0, y),
            point(entry.origin.x + x1.max(x0), y + height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<gpui::Pixels>,
        _window: &mut Window,
        _cx: &mut gpui::Context<Self>,
    ) -> Option<usize> {
        let layout = self.layout.borrow().clone()?;
        let entry = layout.iter().find(|e| {
            let height = px(e.row_count() as f32 * self.line_height);
            point.y >= e.origin.y && point.y < e.origin.y + height
        })?;
        let row = ((f32::from(point.y - entry.origin.y) / self.line_height)
            .floor()
            .max(0.0) as usize)
            .min(entry.row_count() - 1);
        let idx = entry.index_for_point(point.x - entry.origin.x, row, self.line_height);
        let offset = entry.start + idx.min(entry.end - entry.start);
        Some(self.offset_to_utf16(offset))
    }
}

#[cfg(test)]
mod tests {
    use super::CodeEditor;

    #[test]
    fn utf16_to_utf8_within_ascii() {
        assert_eq!(CodeEditor::utf16_to_utf8_within("abc", 0), 0);
        assert_eq!(CodeEditor::utf16_to_utf8_within("abc", 2), 2);
        assert_eq!(CodeEditor::utf16_to_utf8_within("abc", 3), 3);
        assert_eq!(CodeEditor::utf16_to_utf8_within("abc", 99), 3);
    }

    #[test]
    fn utf16_to_utf8_within_cjk_and_emoji() {
        // 中文：1 个 UTF-16 码元 = 3 字节
        assert_eq!(CodeEditor::utf16_to_utf8_within("中文", 1), 3);
        assert_eq!(CodeEditor::utf16_to_utf8_within("中文", 2), 6);
        // emoji：2 个 UTF-16 码元 = 4 字节；落在代理对中间时吞掉整个字符
        assert_eq!(CodeEditor::utf16_to_utf8_within("😀", 1), 4);
        assert_eq!(CodeEditor::utf16_to_utf8_within("😀", 2), 4);
        // 混排 a(1B/1u) 中(3B/1u) 😀(4B/2u)
        assert_eq!(CodeEditor::utf16_to_utf8_within("a中😀", 2), 4);
        assert_eq!(CodeEditor::utf16_to_utf8_within("a中😀", 3), 8);
        assert_eq!(CodeEditor::utf16_to_utf8_within("a中😀", 4), 8);
    }
}
