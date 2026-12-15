//! 用户代码片段（纯逻辑）：前缀匹配、占位符展开（`$1` / `${1:默认}` / `$0`）。
//!
//! 片段以 `(前缀, 模板)` 对传入；展开时把前缀替换为模板（去掉占位符标记），
//! 并把光标放到第一个非零占位符：`${1:文本}` 选中该文本，`$1` 落到空位。

use nn_core::TextDocument;

use crate::commands;
use crate::completion;
use crate::history::History;
use crate::selection::Selection;

/// 去掉占位符标记，返回（净模板, 首个占位符区间）。`$n` 为空位，`${n:text}` 覆盖 text。
fn strip_placeholders(body: &str) -> (String, Option<std::ops::Range<usize>>) {
    let chars: Vec<char> = body.chars().collect();
    let mut out = String::new();
    // (start, end, 编号) —— start/end 为 out 中的字节位置
    let mut markers: Vec<(usize, usize, u32)> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() && chars[i + 1] == '$' {
            out.push('$');
            i += 2;
            continue;
        }
        if chars[i] == '$' && i + 1 < chars.len() && chars[i + 1].is_ascii_digit() {
            let num = u32::from(chars[i + 1] as u8 - b'0');
            markers.push((out.len(), out.len(), num));
            i += 2;
            continue;
        }
        if chars[i] == '$' && i + 1 < chars.len() && chars[i + 1] == '{' {
            let mut j = i + 2;
            let mut num: u32 = 0;
            let mut has_digit = false;
            while j < chars.len() && chars[j].is_ascii_digit() {
                num = num * 10 + u32::from(chars[j] as u8 - b'0');
                has_digit = true;
                j += 1;
            }
            if has_digit && j < chars.len() && chars[j] == ':' {
                j += 1;
                let text_start = out.len();
                while j < chars.len() && chars[j] != '}' {
                    out.push(chars[j]);
                    j += 1;
                }
                let text_end = out.len();
                if j < chars.len() {
                    j += 1; // 跳过 '}'
                }
                markers.push((text_start, text_end, num));
                i = j;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    // 首选第一个非零占位符（文本 / 空位），否则 $0 空位。
    let chosen = markers
        .iter()
        .find(|(_, _, num)| *num != 0)
        .or_else(|| markers.first());
    let placeholder = chosen.map(|(start, end, _)| *start..*end);
    (out, placeholder)
}

/// 若光标前的词匹配片段前缀，展开之；返回是否展开。
pub fn expand(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    snippets: &[(String, String)],
    now: std::time::Instant,
) -> bool {
    if !sel.is_empty() {
        return false;
    }
    let Some((start, word)) = completion::word_prefix(doc, sel.head) else {
        return false;
    };
    let Some((_, body)) = snippets.iter().find(|(prefix, _)| prefix == &word) else {
        return false;
    };
    let (clean, placeholder) = strip_placeholders(body);
    let end = sel.head;
    commands::replace_range(doc, sel, history, start..end, &clean, now);
    if let Some(range) = placeholder {
        let range = (start + range.start)..(start + range.end);
        *sel = Selection {
            anchor: range.start,
            head: range.end,
        };
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(doc: &TextDocument) -> String {
        doc.text_slice(0..doc.len_bytes())
    }

    #[test]
    fn strips_placeholder_defaults_and_selects_first() {
        let (clean, ph) = strip_placeholders("for ${1:i} in ${2:0..n} {\n    $0\n}");
        assert_eq!(clean, "for i in 0..n {\n    \n}");
        // ${1:i} 覆盖 "i"
        assert_eq!(&clean[ph.unwrap()], "i");
    }

    #[test]
    fn plain_dollar_stop_is_empty_cursor() {
        let (clean, ph) = strip_placeholders("if $1 {\n    $0\n}");
        assert_eq!(clean, "if  {\n    \n}");
        let ph = ph.unwrap();
        assert_eq!(ph.start, ph.end);
    }

    #[test]
    fn expand_replaces_prefix_and_selects_placeholder() {
        let mut doc = TextDocument::new("for");
        let mut sel = Selection::collapsed(doc.len_bytes());
        let mut history = History::new();
        let snippets = vec![("for".to_string(), "for ${1:i} in 0..n {}".to_string())];
        let expanded = expand(
            &mut doc,
            &mut sel,
            &mut history,
            &snippets,
            std::time::Instant::now(),
        );
        assert!(expanded);
        assert_eq!(text(&doc), "for i in 0..n {}");
        assert_eq!(&text(&doc)[sel.range()], "i");
    }
}
