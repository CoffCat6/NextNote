//! 基础光标移动、文本输入、删除、粘贴与 Enter / Tab 缩进状态机。
//!
//! nextnote 是纯文本/代码编辑器：Enter 即插入换行（配合 [`auto_indent`]
//! 自动缩进），缩进/反缩进为纯行前缀空格操作，智能配对由 [`SmartPairs`]
//! 参数化（代码编辑器默认 `() [] {} "" ''`）。

use nn_core::TextDocument;

use crate::cursor;
use crate::history::{CommandKind, History, RopeEdit};
use crate::selection::Selection;

use super::formatting::{line_span_for_selection, wrap_or_insert_pair};

// ---------------------------------------------------------------------------
// 移动（含选区延伸）
// ---------------------------------------------------------------------------

/// 移动落点结算：更新 head；非延伸（未按 shift）时塌缩选区。
pub fn settled(sel: &mut Selection, target: usize, extend: bool) {
    sel.head = target;
    if !extend {
        sel.anchor = sel.head;
    }
}

pub fn move_left(doc: &TextDocument, sel: &mut Selection, extend: bool) {
    settled(sel, cursor::left(doc, sel.head), extend);
}

pub fn move_right(doc: &TextDocument, sel: &mut Selection, extend: bool) {
    settled(sel, cursor::right(doc, sel.head), extend);
}

pub fn move_up(doc: &TextDocument, sel: &mut Selection, desired_col: usize, extend: bool) {
    settled(sel, cursor::up(doc, sel.head, desired_col), extend);
}

pub fn move_down(doc: &TextDocument, sel: &mut Selection, desired_col: usize, extend: bool) {
    settled(sel, cursor::down(doc, sel.head, desired_col), extend);
}

pub fn move_home(doc: &TextDocument, sel: &mut Selection, extend: bool) {
    settled(sel, cursor::line_start(doc, sel.head), extend);
}

/// 智能 Home：缩进行首 ↔ 列 0 往返（见 [`cursor::smart_line_start`]）。
pub fn move_smart_home(doc: &TextDocument, sel: &mut Selection, extend: bool) {
    settled(sel, cursor::smart_line_start(doc, sel.head), extend);
}

pub fn move_end(doc: &TextDocument, sel: &mut Selection, extend: bool) {
    settled(sel, cursor::line_end(doc, sel.head), extend);
}

pub fn move_word_left(doc: &TextDocument, sel: &mut Selection, extend: bool) {
    settled(sel, cursor::word_left(doc, sel.head), extend);
}

pub fn move_word_right(doc: &TextDocument, sel: &mut Selection, extend: bool) {
    settled(sel, cursor::word_right(doc, sel.head), extend);
}

/// PageUp：按视口可容纳的逻辑行数上移（至少 1 行）。
pub fn move_page_up(
    doc: &TextDocument,
    sel: &mut Selection,
    lines: usize,
    desired_col: usize,
    extend: bool,
) {
    let line = doc.line_of(sel.head).saturating_sub(lines.max(1));
    settled(sel, doc.offset_at_col(line, desired_col), extend);
}

/// PageDown：按视口可容纳的逻辑行数下移（至少 1 行，钳到末行）。
pub fn move_page_down(
    doc: &TextDocument,
    sel: &mut Selection,
    lines: usize,
    desired_col: usize,
    extend: bool,
) {
    let line = (doc.line_of(sel.head) + lines.max(1)).min(doc.line_count().saturating_sub(1));
    settled(sel, doc.offset_at_col(line, desired_col), extend);
}

/// Ctrl+Home：文档开头。
pub fn move_document_start(sel: &mut Selection, extend: bool) {
    settled(sel, 0, extend);
}

/// Ctrl+End：文档末尾。
pub fn move_document_end(doc: &TextDocument, sel: &mut Selection, extend: bool) {
    settled(sel, doc.len_bytes(), extend);
}

/// Ctrl+L：选中整行（含行尾换行；末行不含额外换行）。
pub fn select_line(doc: &TextDocument, sel: &mut Selection) {
    let range = cursor::line_range(doc, sel.head);
    sel.anchor = range.start;
    sel.head = range.end;
}

/// 全选。
pub fn select_all(doc: &TextDocument, sel: &mut Selection) {
    sel.anchor = 0;
    sel.head = doc.len_bytes();
}

// ---------------------------------------------------------------------------
// 编辑（打字 / 删除 / 粘贴 / Enter）
// ---------------------------------------------------------------------------

/// 在光标处插入文本；选区非空时先替换选区（打字覆盖选区）。
pub fn insert_text(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    text: &str,
    now: std::time::Instant,
) {
    let range = sel.range();
    if range.is_empty() {
        let end = doc.insert(range.start, text);
        history.record(
            RopeEdit::Insert {
                at: range.start,
                text: text.to_string(),
            },
            CommandKind::Input,
            now,
        );
        *sel = Selection::collapsed(end);
    } else {
        replace_range(doc, sel, history, range, text, now);
    }
}

// ---------------------------------------------------------------------------
// 智能配对（参数化集合）
// ---------------------------------------------------------------------------

/// 智能配对集合：[`insert_smart_text`] / [`smart_backspace`] 依据该集合
/// 决定自动补全、跳过闭合与选区包裹行为。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmartPairs {
    /// (开符, 闭符) 对；开闭相同即为对称引号（如 `"`）。
    pub pairs: Vec<(char, char)>,
}

impl SmartPairs {
    /// 任意配对集合。
    pub fn new(pairs: &[(char, char)]) -> Self {
        Self {
            pairs: pairs.to_vec(),
        }
    }

    /// 代码编辑器默认配对：`() [] {} "" ''`。Markdown 强调标记
    /// （`* _ ~ =`）与中文括号/引号不适用纯文本/代码场景，故不含。
    pub fn code() -> Self {
        Self::new(&[('(', ')'), ('[', ']'), ('{', '}'), ('"', '"'), ('\'', '\'')])
    }

    /// `ch` 的配对闭符（对称引号返回自身）。
    pub fn closing_of(&self, ch: char) -> Option<char> {
        self.pairs
            .iter()
            .find(|(open, _)| *open == ch)
            .map(|(_, close)| *close)
    }

    /// `ch` 是否为某配对的闭符。
    pub fn is_closer(&self, ch: char) -> bool {
        self.pairs.iter().any(|(_, close)| *close == ch)
    }
}

impl Default for SmartPairs {
    fn default() -> Self {
        Self::code()
    }
}

fn doc_char_before(doc: &TextDocument, offset: usize) -> Option<(usize, char)> {
    if offset == 0 {
        return None;
    }
    let start = cursor::left(doc, offset);
    doc.text_slice(start..offset)
        .chars()
        .next()
        .map(|c| (start, c))
}

fn doc_char_at(doc: &TextDocument, offset: usize) -> Option<(usize, char)> {
    if offset >= doc.len_bytes() {
        return None;
    }
    let end = cursor::right(doc, offset);
    doc.text_slice(offset..end).chars().next().map(|c| (end, c))
}

/// 智能输入字符（配对集合 `pairs` 参数化）：
/// * 选区非空且输入配对开符 → 自动包裹选区；
/// * 空选区紧贴对应闭合符 → 跳过闭合符而不重复插入；
/// * 空选区后继为空白/行尾/闭合标点且前缀非反斜杠 → 自动补全右半符号并将光标置于中间。
pub fn insert_smart_text(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    pairs: &SmartPairs,
    text: &str,
    now: std::time::Instant,
) {
    let mut chars = text.chars();
    let Some(ch) = chars.next() else {
        return;
    };
    if chars.next().is_some() {
        insert_text(doc, sel, history, text, now);
        return;
    }

    if !sel.is_empty() {
        if let Some(close) = pairs.closing_of(ch) {
            let open_str = ch.to_string();
            let close_str = close.to_string();
            wrap_or_insert_pair(doc, sel, history, &open_str, &close_str, now);
            return;
        }
        insert_text(doc, sel, history, text, now);
        return;
    }

    let head = sel.head;
    let prev = doc_char_before(doc, head).map(|(_, c)| c);
    let next = doc_char_at(doc, head).map(|(_, c)| c);

    // 转义符后直接原样插入
    if prev == Some('\\') {
        insert_text(doc, sel, history, text, now);
        return;
    }

    // 紧邻闭合符时跳过（如 `(|)` 输入 `)` → `()|`，`"|"` 输入 `"` → `""|`）
    if pairs.is_closer(ch) && next == Some(ch) {
        *sel = Selection::collapsed(head + ch.len_utf8());
        return;
    }

    // 自动补全开闭符号
    if let Some(close) = pairs.closing_of(ch) {
        let symmetric = close == ch;
        let next_ok = next.is_none_or(|c| {
            c.is_whitespace()
                || pairs.is_closer(c)
                || matches!(
                    c,
                    ',' | '.' | ';' | ':' | '!' | '?' | '，' | '。' | '；' | '：' | '！' | '？'
                )
        });
        let prev_ok = if symmetric {
            prev != Some(ch) && !prev.is_some_and(|c| c.is_alphanumeric())
        } else {
            true
        };
        if next_ok && prev_ok {
            let pair = format!("{ch}{close}");
            doc.insert(head, &pair);
            history.record(
                RopeEdit::Insert {
                    at: head,
                    text: pair,
                },
                CommandKind::Input,
                now,
            );
            *sel = Selection::collapsed(head + ch.len_utf8());
            return;
        }
    }

    insert_text(doc, sel, history, text, now);
}

/// 智能 Backspace：光标恰好位于空配对符号中间（如 `(|)`、`"|"` 中间）时一并删除左右配对符。
pub fn smart_backspace(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    pairs: &SmartPairs,
    now: std::time::Instant,
) {
    if sel.is_empty()
        && let Some((prev_start, prev_ch)) = doc_char_before(doc, sel.head)
        && let Some((next_end, next_ch)) = doc_char_at(doc, sel.head)
        && pairs
            .closing_of(prev_ch)
            .is_some_and(|close| close == next_ch)
    {
        delete_range(doc, sel, history, prev_start..next_end, now);
        return;
    }
    backspace(doc, sel, history, now);
}

/// Backspace：选区非空删选区；否则删前一个字素（行首则删 `\n` 与上一行合并）。
pub fn backspace(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) {
    if !sel.is_empty() {
        let range = sel.range();
        delete_range(doc, sel, history, range, now);
        return;
    }
    if sel.head == 0 {
        return;
    }
    let start = cursor::left(doc, sel.head);
    delete_range(doc, sel, history, start..sel.head, now);
}

/// Delete（向前删除）：选区非空删选区；否则删后一个字素。
pub fn delete_forward(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) {
    if !sel.is_empty() {
        let range = sel.range();
        delete_range(doc, sel, history, range, now);
        return;
    }
    let end = cursor::right(doc, sel.head);
    if end == sel.head {
        return;
    }
    delete_range(doc, sel, history, sel.head..end, now);
}

/// Ctrl+Backspace：删除光标前的一个词（同时吞掉其前导空白）；有选区则删选区。
///
/// 词界复用 [`cursor::word_left`]（UAX-29，与 Ctrl+← 同一套），
/// 因此 CJK 逐字、拉丁词整体，与主流编辑器一致。
pub fn delete_word_left(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) {
    if !sel.is_empty() {
        let range = sel.range();
        delete_range(doc, sel, history, range, now);
        return;
    }
    if sel.head == 0 {
        return;
    }
    let start = cursor::word_left(doc, sel.head);
    if start == sel.head {
        return;
    }
    delete_range(doc, sel, history, start..sel.head, now);
}

/// Ctrl+Delete：删除光标后的一个词（删到下一个词界）；有选区则删选区。
pub fn delete_word_right(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) {
    if !sel.is_empty() {
        let range = sel.range();
        delete_range(doc, sel, history, range, now);
        return;
    }
    let end = cursor::word_right(doc, sel.head);
    if end == sel.head {
        return;
    }
    delete_range(doc, sel, history, sel.head..end, now);
}

/// 删除光标所在整行（Ctrl+Shift+K）。多行时删掉整行含行尾换行；
/// 末行删掉其前的换行，避免留下多余空行；唯一行则清空内容。
pub fn delete_line(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) {
    let line = doc.line_of(sel.head.min(doc.len_bytes()));
    let range = if line + 1 < doc.line_count() {
        doc.line_start(line)..doc.line_start(line + 1)
    } else if line > 0 {
        doc.line_end(line - 1)..doc.line_end(line)
    } else {
        0..doc.line_end(0)
    };
    delete_range(doc, sel, history, range, now);
}

/// 用文本替换给定区间，整批记录事务（选区替换 / IME 提交共用）。
pub fn replace_range(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    range: std::ops::Range<usize>,
    text: &str,
    now: std::time::Instant,
) {
    let removed = doc.delete(range.clone());
    doc.insert(range.start, text);
    history.record_batch(
        vec![
            RopeEdit::Delete {
                range: range.clone(),
                text: removed,
            },
            RopeEdit::Insert {
                at: range.start,
                text: text.to_string(),
            },
        ],
        CommandKind::Input,
        now,
    );
    *sel = Selection::collapsed(range.start + text.len());
}

/// 删除区间并记录（退格/前删/剪切共用）。
pub fn delete_range(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    range: std::ops::Range<usize>,
    now: std::time::Instant,
) {
    let start = range.start;
    let removed = doc.delete(range.clone());
    history.record(
        RopeEdit::Delete {
            range,
            text: removed,
        },
        CommandKind::Delete,
        now,
    );
    *sel = Selection::collapsed(start);
}

/// 选区文本（复制用；塌缩时为空）。
pub fn selection_text(doc: &TextDocument, sel: &Selection) -> String {
    doc.text_slice(sel.range())
}

/// 粘贴：替换选区或插入，文本可含换行（跨行文本原样落盘）。
pub fn paste(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    text: &str,
    now: std::time::Instant,
) {
    insert_text(doc, sel, history, text, now);
}

/// 矩形（列）粘贴：多光标 + 多行剪贴板时，把第 i 行分配给第 i 个光标
/// （按起点降序应用，避免偏移污染；不足时循环最后一行的单行语义可接受，
/// 剪贴板行数少于光标数时多余光标各取一行——与常见编辑器一致）。单事务可撤销。
///
/// 每个光标各自替换自己的选区（或插入）等长的一行；光标落到该行末尾。
pub fn paste_rectangular(
    doc: &mut TextDocument,
    cursors: &mut [Selection],
    history: &mut History,
    text: &str,
    now: std::time::Instant,
) {
    let mut lines: Vec<&str> = text.split('\n').collect();
    // 尾随换行产生的空末行不分配（矩形粘贴按行分配，末行空白无意义）
    if lines.last() == Some(&"") && text.ends_with('\n') {
        lines.pop();
    }
    if lines.is_empty() {
        return;
    }
    let mut order: Vec<usize> = (0..cursors.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(cursors[i].start()));
    for i in order {
        let line = lines[i % lines.len()];
        if let Some(sel) = cursors.get_mut(i) {
            paste(doc, sel, history, line, now);
        }
    }
}

// ---------------------------------------------------------------------------
// Enter 与自动缩进
// ---------------------------------------------------------------------------

/// Enter（通用版）：选区非空先删除选区，再插入单个换行。
///
/// nextnote 无 Markdown 块模型：列表/引用续行、表格跳格等分支不复存在，
/// 换行即换行。需要继承缩进的调用方随后调用 [`auto_indent`]（两者为
/// 独立命令，UI 层可按语言/配置自由组合）。
pub fn enter(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) {
    if !sel.is_empty() {
        let range = sel.range();
        delete_range(doc, sel, history, range, now);
    }
    insert_text(doc, sel, history, "\n", now);
}

/// 自动缩进单位（一层缩进 = 4 空格）。
const INDENT_UNIT: &str = "    ";

/// 开括号行尾集合：上一行以此结尾时 auto_indent 额外加一层缩进。
const OPEN_BRACKETS: [char; 3] = ['{', '[', '('];

/// 自动缩进（Enter 后调用）：把光标**上一行**的前导空白原样复制到
/// 光标处（Enter 后光标在新行行首），继承既有缩进层级；上一行内容
/// 以 `{`/`[`/`(` 结尾时额外追加一层缩进（[`INDENT_UNIT`]，4 空格）。
/// 光标在首行（无上一行）或上一行无前导空白且非开括号行尾时原地不动。
pub fn auto_indent(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) {
    auto_indent_with(doc, sel, history, INDENT_UNIT, now);
}

/// 同 [`auto_indent`]，但额外一层缩进使用调用方给定的单位
/// （跟随文件缩进风格：空格 N 个或一个 Tab）。
pub fn auto_indent_with(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    unit: &str,
    now: std::time::Instant,
) {
    let line = doc.line_of(sel.head);
    if line == 0 {
        return;
    }
    let prev_start = doc.line_start(line - 1);
    let prev_text = doc.text_slice(prev_start..doc.line_end(line - 1));
    // 前导空白原样继承（Tab/空格混用不重排）
    let mut target: String = prev_text
        .chars()
        .take_while(|c| c.is_whitespace())
        .collect();
    // 开括号行尾 → 额外一层缩进（trim_end 容忍行尾拖尾空格）
    if prev_text.trim_end().ends_with(OPEN_BRACKETS) {
        target.push_str(unit);
    }
    if target.is_empty() {
        return;
    }
    insert_text(doc, sel, history, &target, now);
}

/// 输入 `}` 前的反缩进：仅当光标前（本行行首到光标）全是空白时，
/// 删除至多一个缩进单位。返回是否发生了反缩进。
pub fn dedent_on_close_brace(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    unit: &str,
    now: std::time::Instant,
) -> bool {
    if !sel.is_empty() {
        return false;
    }
    let line = doc.line_of(sel.head);
    let start = doc.line_start(line);
    if start == sel.head {
        return false;
    }
    let prefix = doc.text_slice(start..sel.head);
    if !prefix.chars().all(|c| c == ' ' || c == '\t') {
        return false;
    }
    let unit_len = unit.len().max(1);
    let remove = prefix.len().min(unit_len);
    if remove == 0 {
        return false;
    }
    delete_range(doc, sel, history, (sel.head - remove)..sel.head, now);
    true
}

// ---------------------------------------------------------------------------
// 缩进 / 反缩进（纯行前缀空格操作，无表格跳格分支）
// ---------------------------------------------------------------------------

/// 可配置宽度的缩进（Tab）：为选中行前加 `spaces` 个空格。
pub fn indent_with(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    spaces: usize,
    now: std::time::Instant,
) {
    let width = spaces.clamp(1, 8);
    let pad = " ".repeat(width);
    let start_line = doc.line_of(sel.start());
    let end_line = doc.line_of(sel.end());
    for line in (start_line..=end_line).rev() {
        let line_start = doc.line_start(line);
        let mut temp_sel = Selection::collapsed(line_start);
        insert_text(doc, &mut temp_sel, history, &pad, now);
    }
    let count = end_line - start_line + 1;
    if sel.is_collapsed() {
        sel.anchor += width;
        sel.head += width;
    } else if sel.anchor <= sel.head {
        sel.anchor += width;
        sel.head += width * count;
    } else {
        sel.head += width;
        sel.anchor += width * count;
    }
}

/// 可配置宽度的反缩进（Shift+Tab）：减少最多 `spaces` 个前导空格。
pub fn outdent_with(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    spaces: usize,
    now: std::time::Instant,
) {
    let width = spaces.clamp(1, 8);
    let start_line = doc.line_of(sel.start());
    let end_line = doc.line_of(sel.end());
    let mut removed_first = 0;
    let mut removed_total = 0;
    for line in (start_line..=end_line).rev() {
        let line_start = doc.line_start(line);
        let line_end = doc.line_end(line);
        let text = doc.text_slice(line_start..line_end);
        let count = text.chars().take_while(|&c| c == ' ').count().min(width);
        if count > 0 {
            let mut temp_sel = Selection::collapsed(line_start);
            delete_range(
                doc,
                &mut temp_sel,
                history,
                line_start..line_start + count,
                now,
            );
            removed_total += count;
            if line == start_line {
                removed_first = count;
            }
        }
    }
    if sel.is_collapsed() {
        sel.anchor = sel.anchor.saturating_sub(removed_first);
        sel.head = sel.anchor;
    } else if sel.anchor <= sel.head {
        sel.anchor = sel.anchor.saturating_sub(removed_first);
        sel.head = sel.head.saturating_sub(removed_total);
    } else {
        sel.head = sel.head.saturating_sub(removed_first);
        sel.anchor = sel.anchor.saturating_sub(removed_total);
    }
}

/// 行注释切换（`Ctrl+/`）：选中行全部已注释则取消，否则统一加注释。
///
/// 注释符插在行首缩进之后；空行不参与「是否已注释」判断，也不会被改动。
/// 行注释语法由语言注册表提供（`Language::line_comment`）。
pub fn toggle_line_comment(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    prefix: &str,
    now: std::time::Instant,
) {
    if prefix.is_empty() {
        return;
    }
    let start_line = doc.line_of(sel.start());
    let end_line = doc.line_of(sel.end());
    let mut lines = Vec::new();
    let mut has_code = false;
    let mut all_commented = true;
    for line in start_line..=end_line {
        let line_start = doc.line_start(line);
        let line_end = doc.line_end(line);
        let text = doc.text_slice(line_start..line_end);
        if text.trim().is_empty() {
            lines.push((line_start, text.len(), text, true));
            continue;
        }
        has_code = true;
        let indent = text.len() - text.trim_start().len();
        if !text[indent..].starts_with(prefix) {
            all_commented = false;
        }
        lines.push((line_start, indent, text, false));
    }
    if !has_code {
        return;
    }

    #[derive(Clone, Copy)]
    struct CommentEdit {
        at: usize,
        remove: usize,
        insert: usize,
    }
    let mut edits = Vec::new();
    for (line_start, indent, text, blank) in &lines {
        if *blank {
            continue;
        }
        if all_commented {
            let at = line_start + indent;
            let mut remove = prefix.len();
            // 注释符后紧跟的一个空格也一并删除，避免反复切换累积空格
            if text[indent + prefix.len()..].starts_with(' ') {
                remove += 1;
            }
            edits.push(CommentEdit {
                at,
                remove,
                insert: 0,
            });
        } else {
            edits.push(CommentEdit {
                at: line_start + indent,
                remove: 0,
                insert: prefix.len() + 1,
            });
        }
    }
    if edits.is_empty() {
        return;
    }

    let anchor = sel.anchor;
    let head = sel.head;
    for edit in edits.iter().rev() {
        let mut temp_sel = Selection::collapsed(edit.at);
        if edit.remove > 0 {
            delete_range(
                doc,
                &mut temp_sel,
                history,
                edit.at..edit.at + edit.remove,
                now,
            );
        }
        if edit.insert > 0 {
            let text = format!("{prefix} ");
            insert_text(doc, &mut temp_sel, history, &text, now);
        }
    }

    // 所有编辑都在原始坐标系里记录；统一映射一次，避免逐条修正在
    // 降序编辑时反向累加。
    let mut ascending = edits;
    ascending.sort_by_key(|edit| edit.at);
    let map = |pos: usize| -> usize {
        let mut shift: isize = 0;
        for edit in &ascending {
            let removed_end = edit.at + edit.remove;
            let inserted = edit.insert as isize;
            if pos >= removed_end {
                shift += inserted - edit.remove as isize;
            } else if pos > edit.at {
                let inside = (pos - edit.at).min(edit.insert);
                return (edit.at as isize + shift + inside as isize).max(0) as usize;
            }
        }
        (pos as isize + shift).max(0) as usize
    };
    sel.anchor = map(anchor);
    sel.head = map(head);
}

/// 切换块注释：选区（或当前行）用 `open`/`close` 包裹；已包裹则剥离。
///
/// `open`/`close` 由调用方按语言提供（不支持块注释的语言不应调用本函数）。
pub fn toggle_block_comment(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    open: &str,
    close: &str,
    now: std::time::Instant,
) -> bool {
    if open.is_empty() || close.is_empty() {
        return false;
    }
    let range = if sel.is_empty() {
        let line = doc.line_of(sel.head.min(doc.len_bytes()));
        doc.line_start(line)..doc.line_end(line)
    } else {
        sel.range()
    };
    // 已包裹（选区两侧紧邻 open/close）→ 剥离
    let before_start = range.start.saturating_sub(open.len());
    let after_end = (range.end + close.len()).min(doc.len_bytes());
    if range.start >= open.len()
        && after_end - range.end == close.len()
        && doc.text_slice(before_start..range.start) == open
        && doc.text_slice(range.end..after_end) == close
    {
        let inner = doc.text_slice(range.clone());
        let inner_len = inner.len();
        replace_range(doc, sel, history, before_start..after_end, &inner, now);
        *sel = Selection {
            anchor: before_start,
            head: before_start + inner_len,
        };
        return true;
    }
    // 未包裹 → 用 open+inner+close 替换，之后选中 inner
    let inner = doc.text_slice(range.clone());
    let inner_len = inner.len();
    let wrapped = format!("{open}{inner}{close}");
    let inner_start = range.start + open.len();
    replace_range(doc, sel, history, range.clone(), &wrapped, now);
    *sel = Selection {
        anchor: inner_start,
        head: inner_start + inner_len,
    };
    true
}

// ---------------------------------------------------------------------------
// 合并行 / 插入空行 / 删除到行首尾 / 字符转置
// ---------------------------------------------------------------------------

/// 把多行文本合并为一行（不含换行符）：首行保留缩进并裁掉行尾空白；
/// 空行忽略；后续各行去前导空白后用单个空格连接。用于「合并行」命令。
pub(crate) fn join_line_texts(lines: &[String]) -> String {
    let mut out = String::new();
    for (index, line) in lines.iter().enumerate() {
        if index == 0 {
            out.push_str(line.trim_end());
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
        out.push_str(trimmed);
    }
    out
}

/// 合并当前行与下一行（折叠光标），或合并选区覆盖的整块多行为一行。
pub fn join_lines(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let (start_line, mut end_line) = line_span_for_selection(doc, sel);
    if end_line == start_line {
        // 折叠光标 / 单行选区：至少并入下一行
        if start_line + 1 >= doc.line_count() {
            return false;
        }
        end_line = start_line + 1;
    }
    let start = doc.line_start(start_line);
    let last_end = doc.line_end(end_line);
    let end = if end_line + 1 < doc.line_count() {
        doc.line_start(end_line + 1)
    } else {
        last_end
    };
    let trailing_newline = end > last_end;
    let lines: Vec<String> = (start_line..=end_line)
        .map(|line| doc.text_slice(doc.line_start(line)..doc.line_end(line)))
        .collect();
    let joined = join_line_texts(&lines);
    let mut text = joined.clone();
    if trailing_newline {
        text.push('\n');
    }
    if doc.text_slice(start..end) == text {
        return false;
    }
    replace_range(doc, sel, history, start..end, &text, now);
    *sel = Selection::collapsed(start + joined.len());
    true
}

/// 在当前行下方插入空行并把光标移到新行（`Ctrl+Enter`）。
pub fn insert_line_below(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let line = doc.line_of(sel.head.min(doc.len_bytes()));
    let end = doc.line_end(line);
    replace_range(doc, sel, history, end..end, "\n", now);
    *sel = Selection::collapsed(end + 1);
    true
}

/// 在当前行上方插入空行并把光标移到新行（`Ctrl+Shift+Enter`）。
pub fn insert_line_above(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let line = doc.line_of(sel.head.min(doc.len_bytes()));
    let start = doc.line_start(line);
    replace_range(doc, sel, history, start..start, "\n", now);
    *sel = Selection::collapsed(start);
    true
}

/// 删除到行尾：折叠光标删光标到行尾；有选区删选区。
pub fn delete_to_line_end(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let range = if sel.is_empty() {
        let head = sel.head.min(doc.len_bytes());
        let line = doc.line_of(head);
        head..doc.line_end(line)
    } else {
        sel.range()
    };
    if range.is_empty() {
        return false;
    }
    let start = range.start;
    delete_range(doc, sel, history, range, now);
    *sel = Selection::collapsed(start);
    true
}

/// 删除到行首：折叠光标删行首到光标；有选区删选区。
pub fn delete_to_line_start(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let range = if sel.is_empty() {
        let head = sel.head.min(doc.len_bytes());
        let line = doc.line_of(head);
        doc.line_start(line)..head
    } else {
        sel.range()
    };
    if range.is_empty() {
        return false;
    }
    let start = range.start;
    delete_range(doc, sel, history, range, now);
    *sel = Selection::collapsed(start);
    true
}

/// 交换光标前后的两个字符（Emacs `Ctrl+T`）；在行尾时交换前两个字符。
/// 折叠光标才动作；选区非空、或光标在行首时无操作。
pub fn transpose_chars(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    if !sel.is_empty() {
        return false;
    }
    let head = sel.head.min(doc.len_bytes());
    let line = doc.line_of(head);
    let line_start = doc.line_start(line);
    let line_end = doc.line_end(line);
    let rel = head - line_start;
    if rel == 0 {
        return false;
    }
    let line_text = doc.text_slice(line_start..line_end);
    let chars: Vec<(usize, usize)> = line_text
        .char_indices()
        .map(|(i, c)| (i, i + c.len_utf8()))
        .collect();
    if chars.len() < 2 {
        return false;
    }
    // 行中：交换光标前一个字符与光标处字符；行尾/非边界：交换最后两个字符。
    let pair = chars
        .iter()
        .position(|(start, _)| *start == rel)
        .map(|index| (index - 1, index)); // index >= 1（rel > 0）
    let (i, j) = pair.unwrap_or((chars.len() - 2, chars.len() - 1));
    let first = &line_text[chars[i].0..chars[i].1];
    let second = &line_text[chars[j].0..chars[j].1];
    let swapped = format!("{second}{first}");
    let start = line_start + chars[i].0;
    let end = line_start + chars[j].1;
    replace_range(doc, sel, history, start..end, &swapped, now);
    *sel = Selection::collapsed(end);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn text(d: &TextDocument) -> String {
        d.text_slice(0..d.len_bytes())
    }

    #[test]
    fn join_lines_merges_current_with_next() {
        let mut d = TextDocument::new("foo(\n    bar)\nbaz");
        let mut sel = Selection::collapsed(2); // 第一行内
        let mut h = History::new();
        assert!(join_lines(&mut d, &mut sel, &mut h, Instant::now()));
        assert_eq!(text(&d), "foo( bar)\nbaz");
    }

    #[test]
    fn join_lines_merges_selected_block_and_drops_blank_lines() {
        let mut d = TextDocument::new("a\n\n  b\nc\nd");
        let mut sel = Selection {
            anchor: 0,
            head: d.line_start(3),
        }; // 行 0..2
        let mut h = History::new();
        assert!(join_lines(&mut d, &mut sel, &mut h, Instant::now()));
        assert_eq!(text(&d), "a b\nc\nd");
    }

    #[test]
    fn join_lines_noop_on_last_single_line() {
        let mut d = TextDocument::new("only");
        let mut sel = Selection::collapsed(0);
        let mut h = History::new();
        assert!(!join_lines(&mut d, &mut sel, &mut h, Instant::now()));
        assert_eq!(text(&d), "only");
    }

    #[test]
    fn insert_line_below_and_above_position_cursor() {
        let mut d = TextDocument::new("aa\nbb");
        let mut sel = Selection::collapsed(1);
        let mut h = History::new();
        assert!(insert_line_below(&mut d, &mut sel, &mut h, Instant::now()));
        assert_eq!(text(&d), "aa\n\nbb");
        assert_eq!(sel.head, 3); // 新空行行首

        let mut sel = Selection::collapsed(0);
        assert!(insert_line_above(&mut d, &mut sel, &mut h, Instant::now()));
        assert_eq!(text(&d), "\naa\n\nbb");
        assert_eq!(sel.head, 0);
    }

    #[test]
    fn delete_to_line_end_and_start() {
        let mut h = History::new();
        let mut d = TextDocument::new("hello world");
        let mut sel = Selection::collapsed(5);
        assert!(delete_to_line_end(&mut d, &mut sel, &mut h, Instant::now()));
        assert_eq!(text(&d), "hello");
        assert_eq!(sel.head, 5);

        let mut d = TextDocument::new("hello world");
        let mut sel = Selection::collapsed(5);
        assert!(delete_to_line_start(
            &mut d,
            &mut sel,
            &mut h,
            Instant::now()
        ));
        assert_eq!(text(&d), " world");
        assert_eq!(sel.head, 0);
        // 已在行首删到行首 → no-op
        assert!(!delete_to_line_start(
            &mut d,
            &mut sel,
            &mut h,
            Instant::now()
        ));
    }

    #[test]
    fn transpose_swaps_prev_and_current_char() {
        let mut d = TextDocument::new("abc");
        let mut sel = Selection::collapsed(1); // a|bc
        let mut h = History::new();
        assert!(transpose_chars(&mut d, &mut sel, &mut h, Instant::now()));
        assert_eq!(text(&d), "bac");
        assert_eq!(sel.head, 2);
        // 行首 no-op
        let mut sel = Selection::collapsed(0);
        assert!(!transpose_chars(&mut d, &mut sel, &mut h, Instant::now()));
    }

    #[test]
    fn transpose_at_line_end_swaps_last_two() {
        let mut d = TextDocument::new("abc\ndef");
        let mut sel = Selection::collapsed(3); // 行 0 末
        let mut h = History::new();
        assert!(transpose_chars(&mut d, &mut sel, &mut h, Instant::now()));
        assert_eq!(text(&d), "acb\ndef");
    }

    #[test]
    fn join_line_texts_skips_blanks_and_trims() {
        let lines = vec![
            "  a  ".to_string(),
            String::new(),
            "   b".to_string(),
            "c".to_string(),
        ];
        assert_eq!(join_line_texts(&lines), "  a b c");
    }

    #[test]
    fn toggle_block_comment_wraps_and_unwraps_current_line() {
        let mut h = History::new();
        let mut d = TextDocument::new("let x = 1;");
        let mut sel = Selection::collapsed(0);
        assert!(toggle_block_comment(
            &mut d,
            &mut sel,
            &mut h,
            "/*",
            "*/",
            Instant::now()
        ));
        assert_eq!(text(&d), "/*let x = 1;*/");
        assert!(toggle_block_comment(
            &mut d,
            &mut sel,
            &mut h,
            "/*",
            "*/",
            Instant::now()
        ));
        assert_eq!(text(&d), "let x = 1;");
    }

    #[test]
    fn toggle_block_comment_wraps_selection_and_keeps_it_selected() {
        let mut h = History::new();
        let mut d = TextDocument::new("abc def");
        let mut sel = Selection { anchor: 0, head: 3 };
        assert!(toggle_block_comment(
            &mut d,
            &mut sel,
            &mut h,
            "<!--",
            "-->",
            Instant::now()
        ));
        assert_eq!(text(&d), "<!--abc--> def");
        assert_eq!(sel.range(), 4..7);
    }

    #[test]
    fn delete_word_left_removes_word_and_preceding_space() {
        let mut d = TextDocument::new("hello world");
        let mut sel = Selection::collapsed(d.len_bytes());
        let mut h = History::new();
        delete_word_left(&mut d, &mut sel, &mut h, Instant::now());
        assert_eq!(text(&d), "hello ");
        assert_eq!(sel.head, 6);
        delete_word_left(&mut d, &mut sel, &mut h, Instant::now());
        assert_eq!(text(&d), "");
        assert_eq!(sel.head, 0);
    }

    #[test]
    fn delete_word_right_removes_next_word() {
        let mut d = TextDocument::new("hello world");
        let mut sel = Selection::collapsed(0);
        let mut h = History::new();
        delete_word_right(&mut d, &mut sel, &mut h, Instant::now());
        assert_eq!(text(&d), " world");
        assert_eq!(sel.head, 0);
    }

    #[test]
    fn delete_word_cjk_is_per_character() {
        let mut d = TextDocument::new("中文ab");
        let mut sel = Selection::collapsed(6); // "中文" 之后
        let mut h = History::new();
        delete_word_left(&mut d, &mut sel, &mut h, Instant::now());
        assert_eq!(text(&d), "中ab");
    }

    #[test]
    fn delete_word_with_selection_deletes_selection_only() {
        let mut d = TextDocument::new("abcdef");
        let mut sel = Selection { anchor: 1, head: 4 };
        let mut h = History::new();
        delete_word_right(&mut d, &mut sel, &mut h, Instant::now());
        assert_eq!(text(&d), "aef");
    }

    #[test]
    fn delete_word_undo_restores() {
        let mut d = TextDocument::new("hello world");
        let mut sel = Selection::collapsed(d.len_bytes());
        let mut h = History::new();
        delete_word_left(&mut d, &mut sel, &mut h, Instant::now());
        assert_eq!(text(&d), "hello ");
        h.undo(&mut d);
        assert_eq!(text(&d), "hello world");
    }

    #[test]
    fn delete_line_removes_middle_line_with_newline() {
        let mut d = TextDocument::new("a\nb\nc");
        let mut sel = Selection::collapsed(d.line_start(1));
        let mut h = History::new();
        delete_line(&mut d, &mut sel, &mut h, Instant::now());
        assert_eq!(text(&d), "a\nc");
    }

    #[test]
    fn delete_line_last_line_removes_preceding_newline() {
        let mut d = TextDocument::new("a\nb");
        let mut sel = Selection::collapsed(d.line_start(1));
        let mut h = History::new();
        delete_line(&mut d, &mut sel, &mut h, Instant::now());
        assert_eq!(text(&d), "a");
    }

    #[test]
    fn delete_line_only_line_clears() {
        let mut d = TextDocument::new("abc");
        let mut sel = Selection::collapsed(0);
        let mut h = History::new();
        delete_line(&mut d, &mut sel, &mut h, Instant::now());
        assert_eq!(text(&d), "");
    }
}

#[cfg(test)]
mod indent_tests {
    use super::*;
    use std::time::Instant;

    fn text(d: &TextDocument) -> String {
        d.text_slice(0..d.len_bytes())
    }

    #[test]
    fn auto_indent_with_tab_unit_after_open_brace() {
        let mut d = TextDocument::new("fn main() {");
        let mut sel = Selection::collapsed(d.len_bytes());
        let mut h = History::new();
        enter(&mut d, &mut sel, &mut h, Instant::now());
        auto_indent_with(&mut d, &mut sel, &mut h, "\t", Instant::now());
        assert!(text(&d).ends_with("\n\t"), "开括号行后应追加一个 Tab");
    }

    #[test]
    fn dedent_on_close_brace_removes_one_unit() {
        let mut d = TextDocument::new("    ");
        let mut sel = Selection::collapsed(4);
        let mut h = History::new();
        assert!(dedent_on_close_brace(
            &mut d,
            &mut sel,
            &mut h,
            "    ",
            Instant::now()
        ));
        assert_eq!(text(&d), "");
        assert_eq!(sel.head, 0);
    }

    #[test]
    fn dedent_ignores_non_whitespace_prefix() {
        let mut d = TextDocument::new("  x");
        let mut sel = Selection::collapsed(3);
        let mut h = History::new();
        assert!(!dedent_on_close_brace(
            &mut d,
            &mut sel,
            &mut h,
            "  ",
            Instant::now()
        ));
        assert_eq!(text(&d), "  x");
    }
}
