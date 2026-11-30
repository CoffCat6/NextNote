//! 缩进参考线与括号匹配（纯逻辑，headless 可测）。
//!
//! 缩进参考线：每行前导空格按 tab_width 分组，组深度 >= 1 的缩进级别
//! 画一条竖线；折叠隐藏行不参与。
//!
//! 括号匹配：光标紧邻括号时找配对括号，返回两者的字节偏移；
//! 嵌套用计数器扫描，跨行也可匹配（限量，避免在超大文件上做全文扫描）。

use std::ops::Range;

use nn_core::TextDocument;

const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];
/// 括号配对单向最大扫描距离（字节），防止超大文件卡顿。
const MAX_BRACKET_SPAN: usize = 200_000;

/// 一行的缩进级别：前导空格数 / tab_width 向下取整。
pub fn indent_level(line_text: &str, tab_width: usize) -> usize {
    let width = tab_width.max(1);
    let spaces = line_text.chars().take_while(|c| *c == ' ').count();
    spaces / width
}

/// 光标位置的括号配对。
///
/// 先看光标前一个字符，再看光标所在字符；返回 (开括号偏移, 闭括号偏移)。
pub fn matching_bracket(doc: &TextDocument, cursor: usize) -> Option<(usize, usize)> {
    let len = doc.len_bytes();
    let cursor = cursor.min(len);
    let before = char_before(doc, cursor).filter(|(_, c)| is_bracket(*c));
    let at = (cursor < len)
        .then(|| char_at(doc, cursor))
        .flatten()
        .filter(|(_, c)| is_bracket(*c));
    let (offset, open) = match (before, at) {
        (Some((offset, ch)), _) => (offset, is_open(ch)),
        (None, Some((offset, ch))) => (offset, is_open(ch)),
        (None, None) => return None,
    };
    let ch = doc_char(doc, offset)?;
    if open {
        let close = find_forward(doc, offset, ch, closing_of(ch)?)?;
        Some((offset, close))
    } else {
        let open_offset = find_backward(doc, offset, ch)?;
        Some((open_offset, offset))
    }
}

fn is_bracket(ch: char) -> bool {
    is_open(ch) || PAIRS.iter().any(|(_, close)| *close == ch)
}

fn is_open(ch: char) -> bool {
    PAIRS.iter().any(|(open, _)| *open == ch)
}

fn closing_of(open: char) -> Option<char> {
    PAIRS
        .iter()
        .find(|(o, _)| *o == open)
        .map(|(_, close)| *close)
}

fn opening_of(close: char) -> Option<char> {
    PAIRS
        .iter()
        .find(|(_, c)| *c == close)
        .map(|(open, _)| *open)
}

fn doc_char(doc: &TextDocument, offset: usize) -> Option<char> {
    let end = crate::cursor::right(doc, offset);
    doc.text_slice(offset..end).chars().next()
}

fn char_before(doc: &TextDocument, offset: usize) -> Option<(usize, char)> {
    if offset == 0 {
        return None;
    }
    let start = crate::cursor::left(doc, offset);
    let ch = doc.text_slice(start..offset).chars().next()?;
    Some((start, ch))
}

fn char_at(doc: &TextDocument, offset: usize) -> Option<(usize, char)> {
    if offset >= doc.len_bytes() {
        return None;
    }
    Some((offset, doc_char(doc, offset)?))
}

fn find_forward(doc: &TextDocument, from: usize, open: char, close: char) -> Option<usize> {
    let limit = doc.len_bytes().min(from + MAX_BRACKET_SPAN);
    let mut depth = 0usize;
    let mut offset = from;
    while offset < limit {
        let ch = doc_char(doc, offset)?;
        if ch == open {
            depth += 1;
        } else if ch == close {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(offset);
            }
        }
        offset = crate::cursor::right(doc, offset);
    }
    None
}

fn find_backward(doc: &TextDocument, from: usize, close: char) -> Option<usize> {
    let limit = from.saturating_sub(MAX_BRACKET_SPAN);
    let open = opening_of(close)?;
    // from 是闭括号自身：先记一层，回扫遇到开括号抵消到 0 即配对
    let mut depth = 1usize;
    let mut offset = from;
    while offset > limit {
        let (start, ch) = char_before(doc, offset)?;
        if ch == close {
            depth += 1;
        } else if ch == open {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(start);
            }
        }
        offset = start;
    }
    None
}

/// 选区 / 光标范围之外的配对括号高亮范围（光标紧邻时）。
pub fn bracket_highlight_range(doc: &TextDocument, cursor: usize) -> Option<Range<usize>> {
    let (open, close) = matching_bracket(doc, cursor)?;
    Some(open..close + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indent_level_counts_leading_space_groups() {
        assert_eq!(indent_level("fn a() {", 4), 0);
        assert_eq!(indent_level("    let x = 1;", 4), 1);
        assert_eq!(indent_level("        deep", 4), 2);
        assert_eq!(indent_level("  two", 4), 0, "不足一个 tab 宽度不算一级");
        assert_eq!(indent_level("\tTab", 4), 0, "制表符前缀不按空格计");
        assert_eq!(indent_level("", 4), 0);
    }

    #[test]
    fn bracket_match_forward_and_backward() {
        let doc = TextDocument::new("fn main() {\n    let v = vec![1, 2];\n}");
        // 光标在 '(' 之后（偏移 8）：前字符是 '('
        let (open, close) = matching_bracket(&doc, 8).expect("匹配 ()");
        assert_eq!((open, close), (7, 8));
        // 光标在 '{' 之后（偏移 11）
        let (open, close) = matching_bracket(&doc, 11).expect("匹配 {}");
        assert_eq!((open, close), (10, 36));
        // 光标紧邻闭括号：反向找开括号
        let close_offset = doc.len_bytes();
        let (open, close) = matching_bracket(&doc, close_offset).expect("末尾 } 前匹配");
        assert_eq!((open, close), (10, 36));
    }

    #[test]
    fn nested_and_unbalanced_return_none() {
        let doc = TextDocument::new("((a))");
        assert_eq!(matching_bracket(&doc, 1), Some((0, 4)));
        assert_eq!(matching_bracket(&doc, 2), Some((1, 3)), "内层括号配对内层");
        let unbalanced = TextDocument::new("(abc");
        assert_eq!(matching_bracket(&unbalanced, 1), None);
        let empty = TextDocument::new("");
        assert_eq!(matching_bracket(&empty, 0), None);
    }

    #[test]
    fn non_bracket_cursor_returns_none() {
        let doc = TextDocument::new("abc def");
        assert_eq!(matching_bracket(&doc, 3), None);
        assert_eq!(bracket_highlight_range(&doc, 0), None);
    }

    #[test]
    fn highlight_range_covers_both_brackets() {
        let doc = TextDocument::new("a(b)c");
        assert_eq!(bracket_highlight_range(&doc, 2), Some(1..4));
    }
}
