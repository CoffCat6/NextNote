//! 通用包裹原语与整行移动/复制命令。
//!
//! [`wrap_selection`] / [`wrap_or_insert_pair`] 是与具体标记无关的包裹
//! 原语（供 [`super::editing::SmartPairs`] 与上层快捷键复用）；
//! [`move_lines_up`] / [`move_lines_down`] / [`duplicate_lines`] 为纯行操作。
//! 文本变换（大小写 / 排序 / 去重 / 缩进转换）同样在这里，全部单事务可撤销。

use std::collections::HashSet;
use std::ops::Range;

use nn_core::TextDocument;
use unicode_segmentation::UnicodeSegmentation;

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
pub(crate) fn line_span_for_selection(doc: &TextDocument, sel: &Selection) -> (usize, usize) {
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

// ---------------------------------------------------------------------------
// 文本变换（编辑菜单 / 右键菜单共用；均为单事务）
// ---------------------------------------------------------------------------

/// 大小写 / 命名风格转换模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseMode {
    Upper,
    Lower,
    Title,
    /// camelCase
    Camel,
    /// PascalCase
    Pascal,
    /// snake_case
    Snake,
    /// kebab-case
    Kebab,
    /// CONSTANT_CASE
    Constant,
}

/// 选区所在行块：完整字节区间（含末尾换行）、各行内容、是否带尾随换行。
fn selected_line_block(doc: &TextDocument, sel: &Selection) -> (Range<usize>, Vec<String>, bool) {
    let (start_line, end_line) = line_span_for_selection(doc, sel);
    let start = doc.line_start(start_line);
    let last_end = doc.line_end(end_line);
    let end = if end_line + 1 < doc.line_count() {
        doc.line_start(end_line + 1)
    } else {
        last_end
    };
    let trailing_newline = end > last_end;
    let lines = (start_line..=end_line)
        .map(|line| doc.text_slice(doc.line_start(line)..doc.line_end(line)))
        .collect();
    (start..end, lines, trailing_newline)
}

/// 对选区覆盖的整行块应用变换，文本变化时记为单个事务并重新选中该块。
fn apply_line_transform(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
    transform: impl FnOnce(Vec<String>) -> Vec<String>,
) -> bool {
    let was_collapsed = sel.is_empty();
    let local = sel
        .head
        .saturating_sub(doc.line_start(line_span_for_selection(doc, sel).0));
    let (range, lines, trailing_newline) = selected_line_block(doc, sel);
    let new_lines = transform(lines);
    let text = if new_lines.is_empty() {
        // 空块（例如删除空行把整段删光）：连同行尾换行一起删除
        String::new()
    } else {
        let mut text = new_lines.join("\n");
        if trailing_newline {
            text.push('\n');
        }
        text
    };
    if doc.text_slice(range.clone()) == text {
        return false;
    }
    replace_range(doc, sel, history, range.clone(), &text, now);
    *sel = if was_collapsed {
        Selection::collapsed((range.start + local).min(range.start + text.len()))
    } else {
        Selection {
            anchor: range.start,
            head: (range.start + text.len()).min(doc.len_bytes()),
        }
    };
    true
}

/// 大小写转换：有选区转换选区，无选区转换当前行内容；保留选中范围。
pub fn transform_case(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    mode: CaseMode,
    now: std::time::Instant,
) -> bool {
    let range = if sel.is_empty() {
        let line = doc.line_of(sel.head.min(doc.len_bytes()));
        doc.line_start(line)..doc.line_end(line)
    } else {
        sel.range()
    };
    if range.is_empty() {
        return false;
    }
    let was_collapsed = sel.is_empty();
    let local = sel.head.saturating_sub(range.start);
    let original = doc.text_slice(range.clone());
    let transformed = match mode {
        CaseMode::Upper => original.to_uppercase(),
        CaseMode::Lower => original.to_lowercase(),
        CaseMode::Title => title_case(&original),
        other => convert_case(&original, other),
    };
    if transformed == original {
        return false;
    }
    replace_range(doc, sel, history, range.clone(), &transformed, now);
    *sel = if was_collapsed {
        Selection::collapsed((range.start + local).min(range.start + transformed.len()))
    } else {
        Selection {
            anchor: range.start,
            head: (range.start + transformed.len()).min(doc.len_bytes()),
        }
    };
    true
}

/// 标题式大小写：每个词首字母大写、其余小写；词界按 UAX-29
/// （`don't` 不会被拆成 `Don'T`）。
fn title_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (start, word) in text.split_word_bound_indices() {
        out.push_str(&text[last..start]);
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            if first.is_alphabetic() {
                out.extend(first.to_uppercase());
            } else {
                out.push(first);
            }
            out.extend(chars.flat_map(char::to_lowercase));
        }
        last = start + word.len();
    }
    out.push_str(&text[last..]);
    out
}

/// 把文本切成“标识符词”：以空白 / `_` / `-` / `.` 等非字母数字为界，
/// 并在 camelCase、HTTPWord 等大小写边界处再切分。供命名风格转换使用。
fn split_identifier_words(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut words = Vec::new();
    let mut current = String::new();
    for (index, &c) in chars.iter().enumerate() {
        if !c.is_alphanumeric() {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
            continue;
        }
        if !current.is_empty() {
            let prev = chars[index - 1];
            let next = chars.get(index + 1).copied();
            let boundary = (c.is_uppercase() && (prev.is_lowercase() || prev.is_ascii_digit()))
                || (c.is_uppercase()
                    && prev.is_uppercase()
                    && next.is_some_and(|n| n.is_lowercase()));
            if boundary {
                words.push(std::mem::take(&mut current));
            }
        }
        current.push(c);
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

/// 首字母大写、其余小写。
fn capitalize_lower(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => {
            let mut out: String = first.to_uppercase().collect();
            out.push_str(&chars.as_str().to_lowercase());
            out
        }
        None => String::new(),
    }
}

/// 命名风格转换（camel / pascal / snake / kebab / constant）。
/// 无可用词时原样返回（避免把整行清空）。
fn convert_case(text: &str, mode: CaseMode) -> String {
    let words = split_identifier_words(text);
    if words.is_empty() {
        return text.to_string();
    }
    match mode {
        CaseMode::Camel => words
            .iter()
            .enumerate()
            .map(|(index, word)| {
                if index == 0 {
                    word.to_lowercase()
                } else {
                    capitalize_lower(word)
                }
            })
            .collect(),
        CaseMode::Pascal => words.iter().map(|word| capitalize_lower(word)).collect(),
        CaseMode::Snake => words
            .iter()
            .map(|word| word.to_lowercase())
            .collect::<Vec<_>>()
            .join("_"),
        CaseMode::Kebab => words
            .iter()
            .map(|word| word.to_lowercase())
            .collect::<Vec<_>>()
            .join("-"),
        CaseMode::Constant => words
            .iter()
            .map(|word| word.to_uppercase())
            .collect::<Vec<_>>()
            .join("_"),
        // Upper / Lower / Title 走各自分支，不会到这里。
        _ => text.to_string(),
    }
}

/// 行排序模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortMode {
    /// 升序（字节序，区分大小写）。
    Ascending,
    /// 降序（字节序）。
    Descending,
    /// 忽略大小写升序。
    IgnoreCase,
    /// 按行长度（字符数）升序。
    ByLength,
}

/// 行排序（稳定、按字节序）。等价于 [`sort_lines_with`] 的升序模式。
pub fn sort_lines(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    sort_lines_with(doc, sel, history, now, SortMode::Ascending)
}

/// 按指定模式排序选区覆盖的行块。
pub fn sort_lines_with(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
    mode: SortMode,
) -> bool {
    apply_line_transform(doc, sel, history, now, |mut lines| {
        match mode {
            SortMode::Ascending => lines.sort(),
            SortMode::Descending => {
                lines.sort();
                lines.reverse();
            }
            SortMode::IgnoreCase => lines.sort_by_key(|line| line.to_lowercase()),
            SortMode::ByLength => lines.sort_by_key(|line| line.chars().count()),
        }
        lines
    })
}

/// 行去重（保留首次出现，删除后续重复）。
pub fn dedupe_lines(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    apply_line_transform(doc, sel, history, now, |lines| {
        let mut seen = HashSet::new();
        lines
            .into_iter()
            .filter(|line| seen.insert(line.clone()))
            .collect()
    })
}

/// 反转行顺序。
pub fn reverse_lines(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    apply_line_transform(doc, sel, history, now, |mut lines| {
        lines.reverse();
        lines
    })
}

/// 删除空白行（只含空格 / Tab 的行也视为空白）。
pub fn remove_blank_lines(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    apply_line_transform(doc, sel, history, now, |lines| {
        lines
            .into_iter()
            .filter(|line| !line.trim().is_empty())
            .collect()
    })
}

/// 修剪行尾空白（空格 / Tab）。
pub fn trim_trailing_whitespace(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    apply_line_transform(doc, sel, history, now, |lines| {
        lines
            .into_iter()
            .map(|line| line.trim_end_matches([' ', '\t']).to_string())
            .collect()
    })
}

/// 前导空白长度（字节）。
fn leading_whitespace_len(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// Tab 缩进转空格：只改**前导** Tab，每个 Tab 展开为 `tab_width` 个空格。
pub fn tabs_to_spaces(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    tab_width: usize,
    now: std::time::Instant,
) -> bool {
    let width = tab_width.max(1);
    apply_line_transform(doc, sel, history, now, |lines| {
        lines
            .into_iter()
            .map(|line| {
                let lead_len = leading_whitespace_len(&line);
                let (lead, rest) = line.split_at(lead_len);
                let mut out = String::with_capacity(line.len() + width);
                for ch in lead.chars() {
                    if ch == '\t' {
                        for _ in 0..width {
                            out.push(' ');
                        }
                    } else {
                        out.push(ch);
                    }
                }
                out.push_str(rest);
                out
            })
            .collect()
    })
}

/// 空格缩进转 Tab：前导空格每 `tab_width` 个合并成一个 Tab，余数保留为空格。
pub fn spaces_to_tabs(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    tab_width: usize,
    now: std::time::Instant,
) -> bool {
    let width = tab_width.max(1);
    apply_line_transform(doc, sel, history, now, |lines| {
        lines
            .into_iter()
            .map(|line| {
                let lead_len = leading_whitespace_len(&line);
                let (lead, rest) = line.split_at(lead_len);
                let mut out = String::with_capacity(line.len());
                let mut spaces = 0;
                let flush = |out: &mut String, spaces: &mut usize| {
                    for _ in 0..(*spaces / width) {
                        out.push('\t');
                    }
                    for _ in 0..(*spaces % width) {
                        out.push(' ');
                    }
                    *spaces = 0;
                };
                for ch in lead.chars() {
                    if ch == ' ' {
                        spaces += 1;
                    } else {
                        flush(&mut out, &mut spaces);
                        out.push(ch);
                    }
                }
                flush(&mut out, &mut spaces);
                out.push_str(rest);
                out
            })
            .collect()
    })
}

// ---------------------------------------------------------------------------
// 多光标整行操作（按行映射，游标升降后按行列还原）
// ---------------------------------------------------------------------------

fn line_col_chars(doc: &TextDocument, offset: usize) -> (usize, usize) {
    let offset = offset.min(doc.len_bytes());
    let line = doc.line_of(offset);
    let start = doc.line_start(line);
    (line, doc.text_slice(start..offset).chars().count())
}

fn distinct_blocks(lines: &[usize]) -> Vec<(usize, usize)> {
    let mut blocks = Vec::new();
    if lines.is_empty() {
        return blocks;
    }
    let mut a = lines[0];
    let mut b = a;
    for &l in &lines[1..] {
        if l == b + 1 {
            b = l;
        } else {
            blocks.push((a, b));
            a = l;
            b = l;
        }
    }
    blocks.push((a, b));
    blocks
}

fn restore_cursors(
    doc: &TextDocument,
    cursors: &mut [Selection],
    originals: &[(usize, usize)],
    map: &std::collections::HashMap<usize, usize>,
) {
    for (i, sel) in cursors.iter_mut().enumerate() {
        let (line, col) = originals[i];
        let new_line = map.get(&line).copied().unwrap_or(line);
        let offset = doc.offset_at_col(new_line, col);
        *sel = Selection::collapsed(offset);
    }
}

/// 多光标整行上移：相邻光标行合并为块整体上移，光标按行列还原。
pub fn move_lines_up_multi(
    doc: &mut TextDocument,
    cursors: &mut [Selection],
    history: &mut History,
    now: std::time::Instant,
) {
    let originals: Vec<(usize, usize)> = cursors
        .iter()
        .map(|sel| line_col_chars(doc, sel.head))
        .collect();
    let mut lines: Vec<usize> = originals.iter().map(|(line, _)| *line).collect();
    lines.sort_unstable();
    lines.dedup();
    let mut map = std::collections::HashMap::new();
    for (a, b) in distinct_blocks(&lines) {
        if a == 0 {
            continue;
        }
        let prev_ls = doc.line_start(a - 1);
        let prev_le = doc.line_end(a - 1);
        let block_ls = doc.line_start(a);
        let block_le = doc.line_end(b);
        let prev_text = doc.text_slice(prev_ls..prev_le);
        let block_text = doc.text_slice(block_ls..block_le);
        let replacement = format!("{block_text}\n{prev_text}");
        let mut tmp = Selection::collapsed(0);
        replace_range(doc, &mut tmp, history, prev_ls..block_le, &replacement, now);
        let block_len = b - a + 1;
        for line in a..=b {
            map.insert(line, line - 1);
        }
        map.insert(a - 1, a - 1 + block_len);
    }
    restore_cursors(doc, cursors, &originals, &map);
}

/// 多光标整行下移：从下往上处理块，光标按行列还原。
pub fn move_lines_down_multi(
    doc: &mut TextDocument,
    cursors: &mut [Selection],
    history: &mut History,
    now: std::time::Instant,
) {
    let originals: Vec<(usize, usize)> = cursors
        .iter()
        .map(|sel| line_col_chars(doc, sel.head))
        .collect();
    let mut lines: Vec<usize> = originals.iter().map(|(line, _)| *line).collect();
    lines.sort_unstable();
    lines.dedup();
    let mut map = std::collections::HashMap::new();
    for (a, b) in distinct_blocks(&lines).into_iter().rev() {
        if b + 1 >= doc.line_count() {
            continue;
        }
        let cur_ls = doc.line_start(a);
        let cur_le = doc.line_end(b);
        let next_ls = doc.line_start(b + 1);
        let next_le = doc.line_end(b + 1);
        let cur_text = doc.text_slice(cur_ls..cur_le);
        let next_text = doc.text_slice(next_ls..next_le);
        let replacement = format!("{next_text}\n{cur_text}");
        let mut tmp = Selection::collapsed(0);
        replace_range(doc, &mut tmp, history, cur_ls..next_le, &replacement, now);
        for line in a..=b {
            map.insert(line, line + 1);
        }
        map.insert(b + 1, a);
    }
    restore_cursors(doc, cursors, &originals, &map);
}

/// 多光标复制行：每个不同行下方插入一份副本；光标留在原行（下方副本不抢光标）。
pub fn duplicate_lines_multi(
    doc: &mut TextDocument,
    cursors: &mut [Selection],
    history: &mut History,
    now: std::time::Instant,
) {
    let originals: Vec<(usize, usize)> = cursors
        .iter()
        .map(|sel| line_col_chars(doc, sel.head))
        .collect();
    let mut lines: Vec<usize> = originals.iter().map(|(line, _)| *line).collect();
    lines.sort_unstable();
    lines.dedup();
    let ascending = lines.clone();
    for &line in lines.iter().rev() {
        let ls = doc.line_start(line);
        let le = doc.line_end(line);
        let text = doc.text_slice(ls..le);
        let mut tmp = Selection::collapsed(le);
        replace_range(doc, &mut tmp, history, le..le, &format!("\n{text}"), now);
    }
    let mut map = std::collections::HashMap::new();
    for (line, _) in &originals {
        let below = ascending.iter().filter(|&&x| x < *line).count();
        map.insert(*line, line + below);
    }
    restore_cursors(doc, cursors, &originals, &map);
}

#[cfg(test)]
mod multi_line_tests {
    use super::*;
    use std::time::Instant;

    fn text(d: &TextDocument) -> String {
        d.text_slice(0..d.len_bytes())
    }

    fn cursors_at(doc: &TextDocument, lines: &[usize]) -> Vec<Selection> {
        lines
            .iter()
            .map(|line| Selection::collapsed(doc.line_start(*line)))
            .collect()
    }

    #[test]
    fn move_up_moves_two_cursor_lines_as_block() {
        let mut d = TextDocument::new("a\nb\nc\n");
        let mut cursors = cursors_at(&d, &[1, 2]);
        let mut h = History::new();
        move_lines_up_multi(&mut d, &mut cursors, &mut h, Instant::now());
        assert_eq!(text(&d), "b\nc\na\n");
        // 两个光标跟到第 0、1 行
        assert_eq!(cursors[0].head, d.line_start(0));
        assert_eq!(cursors[1].head, d.line_start(1));
    }

    #[test]
    fn move_down_moves_block_down() {
        let mut d = TextDocument::new("a\nb\nc\n");
        let mut cursors = cursors_at(&d, &[0, 1]);
        let mut h = History::new();
        move_lines_down_multi(&mut d, &mut cursors, &mut h, Instant::now());
        assert_eq!(text(&d), "c\na\nb\n");
        assert_eq!(cursors[0].head, d.line_start(1));
        assert_eq!(cursors[1].head, d.line_start(2));
    }

    #[test]
    fn duplicate_two_cursor_lines_keeps_cursors_on_originals() {
        let mut d = TextDocument::new("a\nb\nc\n");
        let mut cursors = cursors_at(&d, &[1, 2]);
        let mut h = History::new();
        duplicate_lines_multi(&mut d, &mut cursors, &mut h, Instant::now());
        assert_eq!(text(&d), "a\nb\nb\nc\nc\n");
        // 原第 1 行仍在（光标 line1），原第 2 行因上方多出一行而下移到 line3
        assert_eq!(cursors[0].head, d.line_start(1));
        assert_eq!(cursors[1].head, d.line_start(3));
    }
}
