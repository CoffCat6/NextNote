//! 查找与替换（M2：文档内全局查找，字节偏移语义与编辑命令一致）。
//!
//! 匹配按字节子串查找（query 为空时无匹配）；替换经事务记录，
//! 撤销/重做与手打一致。全部替换采用"从后往前"策略：先收集匹配，
//! 再倒序替换，避免偏移漂移；单次事务保证一次撤销恢复全文。

use std::ops::Range;

use nn_core::TextDocument;
use regex::RegexBuilder;

use crate::history::{CommandKind, History, RopeEdit};
use crate::selection::Selection;

/// 查找替换选项（大小写敏感、全字匹配、正则表达式、保留大小写、选区作用域）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub use_regex: bool,
    /// 替换时按匹配文本的大小写形态适配替换文本（仅非正则模式生效）。
    pub preserve_case: bool,
    /// 作用域限制：只匹配完全落在该区间内的命中（选区内查找）。
    pub scope: Option<Range<usize>>,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            case_sensitive: true,
            whole_word: false,
            use_regex: false,
            preserve_case: false,
            scope: None,
        }
    }
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn is_whole_word(text: &str, start: usize, end: usize) -> bool {
    let left_ok = text[..start]
        .chars()
        .next_back()
        .is_none_or(|c| !is_word_char(c));
    let right_ok = text[end..].chars().next().is_none_or(|c| !is_word_char(c));
    left_ok && right_ok
}

/// 校验正则表达式语法是否合法（空串视为合法，供查找栏实时标红提示）。
pub fn is_valid_regex(query: &str) -> bool {
    query.is_empty() || RegexBuilder::new(query).build().is_ok()
}

/// 把 `\1`..`\9` 形式的反向引用归一为 regex crate 的 `$1`..`$9` 模板语法。
fn normalize_backrefs(template: &str) -> String {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.peek() {
                Some(d @ '1'..='9') => {
                    out.push('$');
                    out.push(*d);
                    chars.next();
                }
                Some('\\') => {
                    out.push('\\');
                    chars.next();
                }
                _ => out.push(c),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// 正则替换模板展开：支持 `$1`..`$9` / `${name}` 与 `\1` 形式反向引用。
/// `start` 必须是一个匹配的起始偏移（展开该处匹配的捕获组）。
fn expand_regex_replacement(re: &regex::Regex, template: &str, text: &str, start: usize) -> String {
    let normalized = normalize_backrefs(template);
    if let Some(caps) = re.captures_at(text, start)
        && caps.get(0).is_some_and(|m| m.start() == start)
    {
        let mut out = String::new();
        caps.expand(&normalized, &mut out);
        return out;
    }
    normalized
}

/// 按匹配文本的大小写形态适配替换文本（保留大小写）：
/// 全大写 → 全大写；全小写 → 全小写；首字母大写 → 首字母大写；其余原样。
fn apply_preserve_case(matched: &str, replacement: &str) -> String {
    if matched.chars().all(|c| !c.is_alphabetic()) {
        return replacement.to_string();
    }
    let has_lower = matched.chars().any(char::is_lowercase);
    let has_upper = matched.chars().any(char::is_uppercase);
    if has_upper && !has_lower {
        replacement.to_uppercase()
    } else if has_lower && !has_upper {
        replacement.to_lowercase()
    } else {
        // 混合大小写：首字母大写形态（如 "Hello"）
        let first_upper = matched.chars().next().is_some_and(char::is_uppercase);
        let rest_lower = matched.chars().skip(1).all(|c| !c.is_uppercase());
        if first_upper && rest_lower {
            let mut out = String::with_capacity(replacement.len() + 8);
            let mut done_first = false;
            for c in replacement.chars() {
                if !done_first && c.is_alphabetic() {
                    out.extend(c.to_uppercase());
                    done_first = true;
                } else {
                    out.extend(c.to_lowercase());
                }
            }
            out
        } else {
            replacement.to_string()
        }
    }
}

/// 替换文本定稿：正则 → 捕获组展开；非正则 + 保留大小写 → 形态适配。
fn finalize_replacement(
    re: Option<&regex::Regex>,
    opts: SearchOptions,
    matched: &str,
    text: &str,
    start: usize,
    replacement: &str,
) -> String {
    if let Some(re) = re {
        expand_regex_replacement(re, replacement, text, start)
    } else if opts.preserve_case {
        apply_preserve_case(matched, replacement)
    } else {
        replacement.to_string()
    }
}

/// 全文所有匹配（升序、不重叠；默认区分大小写）。
pub fn find_all(doc: &TextDocument, query: &str) -> Vec<Range<usize>> {
    find_all_with_search(doc, query, SearchOptions::default())
}

/// 大小写敏感的普通子串分块扫描：逐 Rope 块 + 尾部重叠窗口，跨块匹配不漏；
/// 重叠区可能重复命中，排序去重后返回。**不复制全文**。
fn find_all_chunked(doc: &TextDocument, query: &str) -> Vec<Range<usize>> {
    let qlen = query.len();
    if qlen == 0 {
        return Vec::new();
    }
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut carry = String::new();
    let mut carry_start = 0usize;
    for chunk in doc.text_chunks() {
        let mut buf = std::mem::take(&mut carry);
        buf.push_str(chunk);
        let mut cursor = 0usize;
        while let Some(pos) = buf[cursor..].find(query) {
            let start = cursor + pos;
            let end = start + qlen;
            out.push((carry_start + start)..(carry_start + end));
            cursor = end;
        }
        // 尾部重叠窗口需落在字符边界上（否则切片 panic；CJK 查询尤甚）。
        let mut keep = qlen.saturating_sub(1).min(buf.len());
        while keep < buf.len() && !buf.is_char_boundary(buf.len() - keep) {
            keep += 1;
        }
        carry_start += buf.len() - keep;
        carry = buf[buf.len() - keep..].to_string();
    }
    out.sort_unstable_by_key(|range| range.start);
    out.dedup();
    out
}

/// 全文所有匹配（支持大小写敏感开关，UTF-8 安全）。
pub fn find_all_with_options(
    doc: &TextDocument,
    query: &str,
    case_sensitive: bool,
) -> Vec<Range<usize>> {
    find_all_with_search(
        doc,
        query,
        SearchOptions {
            case_sensitive,
            ..Default::default()
        },
    )
}

/// 全文所有匹配（支持大小写、全字匹配、正则表达式；scope 限定时只保留
/// 完全落在作用域区间内的命中）。
pub fn find_all_with_search(
    doc: &TextDocument,
    query: &str,
    opts: SearchOptions,
) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    // 大小写敏感的普通子串（最常见）：按 Rope 分块扫描，避免整文复制。
    if !opts.use_regex && opts.case_sensitive && !opts.whole_word && opts.scope.is_none() {
        return find_all_chunked(doc, query);
    }
    let text = doc.text();
    let mut out = Vec::new();
    if opts.use_regex {
        let Ok(re) = RegexBuilder::new(query)
            .case_insensitive(!opts.case_sensitive)
            .build()
        else {
            return out;
        };
        for m in re.find_iter(&text) {
            if m.start() < m.end() && (!opts.whole_word || is_whole_word(&text, m.start(), m.end()))
            {
                out.push(m.start()..m.end());
            }
        }
        apply_scope(&mut out, opts.scope);
        return out;
    }

    if opts.case_sensitive {
        let mut cursor = 0;
        while let Some(pos) = text[cursor..].find(query) {
            let start = cursor + pos;
            let end = start + query.len();
            if !opts.whole_word || is_whole_word(&text, start, end) {
                out.push(start..end);
                cursor = end; // 不允许重叠匹配
            } else {
                cursor = start + text[start..].chars().next().map_or(1, char::len_utf8);
            }
        }
        apply_scope(&mut out, opts.scope);
        return out;
    }

    let query_lower: Vec<char> = query.chars().flat_map(|c| c.to_lowercase()).collect();
    if query_lower.is_empty() {
        return out;
    }
    let mut skip_until = 0usize;
    for (start, ch) in text.char_indices() {
        if start < skip_until {
            continue;
        }
        // 快速首字符剪枝
        let mut ch_lower = ch.to_lowercase();
        if ch_lower.next() != Some(query_lower[0]) {
            continue;
        }
        // 逐字符比对小写序列并记录实际原串结束字节偏移
        let mut qi = 0usize;
        let mut matched_end = None;
        'outer: for (rel, c) in text[start..].char_indices() {
            for lc in c.to_lowercase() {
                if qi >= query_lower.len() || lc != query_lower[qi] {
                    break 'outer;
                }
                qi += 1;
                if qi == query_lower.len() {
                    matched_end = Some(start + rel + c.len_utf8());
                    break 'outer;
                }
            }
        }
        if let Some(end) = matched_end
            && (!opts.whole_word || is_whole_word(&text, start, end))
        {
            out.push(start..end);
            skip_until = end;
        }
    }
    apply_scope(&mut out, opts.scope);
    out
}

/// 只保留完全落在作用域内的匹配（升序区间二分截断 + 逐项过滤）。
fn apply_scope(matches: &mut Vec<Range<usize>>, scope: Option<Range<usize>>) {
    let Some(scope) = scope else {
        return;
    };
    matches.retain(|r| r.start >= scope.start && r.end <= scope.end);
}

/// 下一个匹配：起点 ≥ offset 的第一个；到文末环绕开头。
/// （导航 UI 把选区设为匹配区间，光标 head=匹配尾，天然跳到下一个。）
pub fn find_next(doc: &TextDocument, offset: usize, query: &str) -> Option<Range<usize>> {
    find_next_with_search(doc, offset, query, SearchOptions::default())
}

pub fn find_next_with_options(
    doc: &TextDocument,
    offset: usize,
    query: &str,
    case_sensitive: bool,
) -> Option<Range<usize>> {
    find_next_with_search(
        doc,
        offset,
        query,
        SearchOptions {
            case_sensitive,
            ..Default::default()
        },
    )
}

pub fn find_next_with_search(
    doc: &TextDocument,
    offset: usize,
    query: &str,
    opts: SearchOptions,
) -> Option<Range<usize>> {
    let all = find_all_with_search(doc, query, opts);
    if all.is_empty() {
        return None;
    }
    all.iter()
        .find(|range| range.start >= offset)
        .or_else(|| all.first())
        .cloned()
}

/// 上一个匹配：终点 ≤ offset 的最后一个；到文首环绕末尾。
pub fn find_prev(doc: &TextDocument, offset: usize, query: &str) -> Option<Range<usize>> {
    find_prev_with_search(doc, offset, query, SearchOptions::default())
}

pub fn find_prev_with_options(
    doc: &TextDocument,
    offset: usize,
    query: &str,
    case_sensitive: bool,
) -> Option<Range<usize>> {
    find_prev_with_search(
        doc,
        offset,
        query,
        SearchOptions {
            case_sensitive,
            ..Default::default()
        },
    )
}

pub fn find_prev_with_search(
    doc: &TextDocument,
    offset: usize,
    query: &str,
    opts: SearchOptions,
) -> Option<Range<usize>> {
    let all = find_all_with_search(doc, query, opts);
    if all.is_empty() {
        return None;
    }
    all.iter()
        .rev()
        .find(|range| range.end <= offset)
        .or_else(|| all.last())
        .cloned()
}

/// 替换当前选区（调用方保证选区为匹配区间），返回是否发生替换。
pub fn replace_current(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    query: &str,
    replacement: &str,
    now: std::time::Instant,
) -> bool {
    replace_current_with_search(
        doc,
        sel,
        history,
        query,
        replacement,
        SearchOptions::default(),
        now,
    )
}

pub fn replace_current_with_options(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    query: &str,
    replacement: &str,
    case_sensitive: bool,
    now: std::time::Instant,
) -> bool {
    replace_current_with_search(
        doc,
        sel,
        history,
        query,
        replacement,
        SearchOptions {
            case_sensitive,
            ..Default::default()
        },
        now,
    )
}

pub fn replace_current_with_search(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    query: &str,
    replacement: &str,
    opts: SearchOptions,
    now: std::time::Instant,
) -> bool {
    let range = sel.range();
    if query.is_empty() || range.is_empty() {
        return false;
    }
    let slice = doc.text_slice(range.clone());
    let re = if opts.use_regex {
        RegexBuilder::new(query)
            .case_insensitive(!opts.case_sensitive)
            .build()
            .ok()
    } else {
        None
    };
    let matches = if let Some(re) = &re {
        re.find(&slice)
            .is_some_and(|m| m.start() == 0 && m.end() == slice.len())
    } else if opts.case_sensitive {
        slice == query
    } else {
        slice.to_lowercase() == query.to_lowercase()
    };
    let word_ok = !opts.whole_word || is_whole_word(&doc.text(), range.start, range.end);
    if matches && word_ok {
        // 正则 → 捕获组展开（捕获相对选区文本，无需全文定位）；
        // 非正则 + 保留大小写 → 形态适配
        let final_replacement = if let Some(re) = &re {
            let mut out = String::new();
            if let Some(caps) = re.captures(&slice) {
                caps.expand(&normalize_backrefs(replacement), &mut out);
            }
            out
        } else if opts.preserve_case {
            apply_preserve_case(&slice, replacement)
        } else {
            replacement.to_string()
        };
        let removed = doc.delete(range.clone());
        doc.insert(range.start, &final_replacement);
        history.record_batch(
            vec![
                RopeEdit::Delete {
                    range: range.clone(),
                    text: removed,
                },
                RopeEdit::Insert {
                    at: range.start,
                    text: final_replacement.clone(),
                },
            ],
            CommandKind::Input,
            now,
        );
        *sel = Selection::collapsed(range.start + final_replacement.len());
        true
    } else {
        false
    }
}

/// 全部替换：倒序逐个替换（偏移不漂移），单事务撤销。返回替换次数。
pub fn replace_all(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    query: &str,
    replacement: &str,
    now: std::time::Instant,
) -> usize {
    replace_all_with_search(
        doc,
        sel,
        history,
        query,
        replacement,
        SearchOptions::default(),
        now,
    )
}

pub fn replace_all_with_options(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    query: &str,
    replacement: &str,
    case_sensitive: bool,
    now: std::time::Instant,
) -> usize {
    replace_all_with_search(
        doc,
        sel,
        history,
        query,
        replacement,
        SearchOptions {
            case_sensitive,
            ..Default::default()
        },
        now,
    )
}

pub fn replace_all_with_search(
    doc: &mut TextDocument,
    sel: &mut Selection,
    history: &mut History,
    query: &str,
    replacement: &str,
    opts: SearchOptions,
    now: std::time::Instant,
) -> usize {
    let text = doc.text();
    let all = find_all_with_search(doc, query, opts.clone());
    if all.is_empty() {
        return 0;
    }
    let count = all.len();
    // 每个匹配的替换文本先基于原文定稿（捕获组展开 / 保留大小写），
    // 再从后往前应用（偏移不漂移）；单事务撤销
    let re = if opts.use_regex {
        RegexBuilder::new(query)
            .case_insensitive(!opts.case_sensitive)
            .build()
            .ok()
    } else {
        None
    };
    let replacements: Vec<String> = all
        .iter()
        .map(|range| {
            let matched = &text[range.clone()];
            finalize_replacement(
                re.as_ref(),
                opts.clone(),
                matched,
                &text,
                range.start,
                replacement,
            )
        })
        .collect();
    let first_start = all[0].start;
    let first_len = replacements[0].len();
    let mut edits = Vec::with_capacity(count * 2);
    // 从后往前替换（偏移不漂移）；按应用顺序收集，撤销取逆、重做按序重放
    for (range, final_replacement) in all.into_iter().rev().zip(replacements.into_iter().rev()) {
        let removed = doc.delete(range.clone());
        doc.insert(range.start, &final_replacement);
        edits.push(RopeEdit::Delete {
            range: range.clone(),
            text: removed,
        });
        edits.push(RopeEdit::Insert {
            at: range.start,
            text: final_replacement,
        });
    }
    history.record_batch(edits, CommandKind::Input, now);
    // 光标落在首个匹配替换后的文本尾（首个匹配位置不受倒序替换影响）
    *sel = Selection::collapsed(first_start + first_len);
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;

    #[test]
    fn chunked_search_matches_naive_scan_on_large_doc() {
        let text = "alpha beta gamma beta ".repeat(2000);
        let doc = TextDocument::new(&text);
        let got = find_all_with_search(&doc, "beta", SearchOptions::default());
        let mut expected = Vec::new();
        let mut i = 0;
        while let Some(p) = text[i..].find("beta") {
            let s = i + p;
            expected.push(s..s + 4);
            i = s + 4;
        }
        assert_eq!(got, expected);
    }

    #[test]
    fn chunked_search_handles_long_query() {
        let unit = "abcdefghij".repeat(50); // 500 字节
        let text = (unit.clone() + "|").repeat(200);
        let doc = TextDocument::new(&text);
        let got = find_all_with_search(&doc, &unit, SearchOptions::default());
        assert_eq!(got.len(), text.matches(&unit).count());
        for range in &got {
            assert_eq!(&text[range.clone()], unit);
        }
    }

    fn t(ms: u64) -> std::time::Instant {
        std::time::Instant::now() + std::time::Duration::from_millis(ms)
    }

    #[test]
    fn find_all_ordered_nonoverlapping() {
        let doc = TextDocument::new("甲乙甲甲");
        // 甲=3 字节
        assert_eq!(find_all(&doc, "甲"), vec![0..3, 6..9, 9..12]);
        assert_eq!(find_all(&doc, "甲乙"), vec![0..6]);
        assert_eq!(find_all(&doc, ""), Vec::<Range<usize>>::new());
        assert_eq!(find_all(&doc, "丙"), Vec::<Range<usize>>::new());
    }

    #[test]
    fn next_prev_wrap_around() {
        let doc = TextDocument::new("ab cd ab");
        // ab=0..2, cd=3..5, ab=6..8
        assert_eq!(find_next(&doc, 0, "ab"), Some(0..2)); // 光标在首个匹配前
        assert_eq!(find_next(&doc, 2, "ab"), Some(6..8));
        assert_eq!(find_next(&doc, 8, "ab"), Some(0..2)); // 环绕
        assert_eq!(find_prev(&doc, 8, "ab"), Some(6..8));
        assert_eq!(find_prev(&doc, 2, "ab"), Some(0..2));
        assert_eq!(find_prev(&doc, 0, "ab"), Some(6..8)); // 环绕
        assert_eq!(find_next(&doc, 0, "zz"), None);
    }

    #[test]
    fn replace_current_swaps_and_records() {
        let mut doc = TextDocument::new("甲乙甲");
        let mut hist = History::new();
        let mut sel = Selection {
            anchor: 6,
            head: 9, // 第二个"甲"
        };
        assert!(replace_current(
            &mut doc,
            &mut sel,
            &mut hist,
            "甲",
            "丙",
            t(0)
        ));
        assert_eq!(doc.text(), "甲乙丙");
        assert_eq!(sel, Selection::collapsed(9));
        hist.undo(&mut doc);
        assert_eq!(doc.text(), "甲乙甲");
    }

    #[test]
    fn replace_current_rejects_non_match() {
        let mut doc = TextDocument::new("甲乙");
        let mut hist = History::new();
        let mut sel = Selection { anchor: 0, head: 3 };
        assert!(!replace_current(
            &mut doc,
            &mut sel,
            &mut hist,
            "丙",
            "X",
            t(0)
        ));
        assert_eq!(doc.text(), "甲乙");
    }

    #[test]
    fn replace_all_single_undo() {
        let mut doc = TextDocument::new("- 甲\n- 甲\n正文 甲");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);
        let count = replace_all(&mut doc, &mut sel, &mut hist, "甲", "乙", t(0));
        assert_eq!(count, 3);
        assert_eq!(doc.text(), "- 乙\n- 乙\n正文 乙");
        // 光标落在最后一次替换文本之后（首个匹配位置 + 新文本尾）
        assert_eq!(sel, Selection::collapsed(5));
        // 一次撤销全部恢复
        hist.undo(&mut doc);
        assert_eq!(doc.text(), "- 甲\n- 甲\n正文 甲");
        // 重做
        hist.redo(&mut doc);
        assert_eq!(doc.text(), "- 乙\n- 乙\n正文 乙");
    }

    #[test]
    fn replace_all_with_empty_replacement_deletes() {
        let mut doc = TextDocument::new("aXXbXXc");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);
        assert_eq!(
            replace_all(&mut doc, &mut sel, &mut hist, "XX", "", t(0)),
            2
        );
        assert_eq!(doc.text(), "abc");
    }

    #[test]
    fn case_insensitive_search_and_replace() {
        let mut doc = TextDocument::new("Hello 中文 hello HELLO");
        let hits = find_all_with_options(&doc, "hello", false);
        assert_eq!(hits.len(), 3);
        assert_eq!(doc.text_slice(hits[0].clone()), "Hello");
        assert_eq!(doc.text_slice(hits[1].clone()), "hello");
        assert_eq!(doc.text_slice(hits[2].clone()), "HELLO");

        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);
        assert_eq!(
            replace_all_with_options(&mut doc, &mut sel, &mut hist, "hello", "Hi", false, t(0)),
            3
        );
        assert_eq!(doc.text(), "Hi 中文 Hi Hi");
        hist.undo(&mut doc);
        assert_eq!(doc.text(), "Hello 中文 hello HELLO");
    }

    #[test]
    fn whole_word_and_regex_search() {
        let mut doc = TextDocument::new("cat scatter catalog dog1 dog2");
        let whole = find_all_with_search(
            &doc,
            "cat",
            SearchOptions {
                case_sensitive: true,
                whole_word: true,
                ..Default::default()
            },
        );
        assert_eq!(whole, vec![0..3]);

        let regex_hits = find_all_with_search(
            &doc,
            r"dog\d+",
            SearchOptions {
                case_sensitive: true,
                whole_word: false,
                use_regex: true,
                ..Default::default()
            },
        );
        assert_eq!(regex_hits.len(), 2);
        assert_eq!(doc.text_slice(regex_hits[0].clone()), "dog1");
        assert_eq!(doc.text_slice(regex_hits[1].clone()), "dog2");

        // 非法正则不 panic，安全返回空
        let invalid = find_all_with_search(
            &doc,
            "[unclosed",
            SearchOptions {
                use_regex: true,
                ..Default::default()
            },
        );
        assert!(invalid.is_empty());

        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);
        let count = replace_all_with_search(
            &mut doc,
            &mut sel,
            &mut hist,
            r"dog\d+",
            "fox",
            SearchOptions {
                use_regex: true,
                ..Default::default()
            },
            t(0),
        );
        assert_eq!(count, 2);
        assert_eq!(doc.text(), "cat scatter catalog fox fox");
        assert!(is_valid_regex(r"dog\d+"));
        assert!(!is_valid_regex("[unclosed"));
    }

    #[test]
    fn regex_replacement_backreferences() {
        let mut doc = TextDocument::new("alice=1 bob=2");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);
        // $2:$1 形式反向引用
        let count = replace_all_with_search(
            &mut doc,
            &mut sel,
            &mut hist,
            r"(\w+)=(\d+)",
            "$2:$1",
            SearchOptions {
                use_regex: true,
                ..Default::default()
            },
            t(0),
        );
        assert_eq!(count, 2);
        assert_eq!(doc.text(), "1:alice 2:bob");
        hist.undo(&mut doc);
        assert_eq!(doc.text(), "alice=1 bob=2");

        // \1 形式（归一为 $1）
        let count = replace_all_with_search(
            &mut doc,
            &mut sel,
            &mut hist,
            r"(\w+)=(\d+)",
            r"\2=\1",
            SearchOptions {
                use_regex: true,
                ..Default::default()
            },
            t(0),
        );
        assert_eq!(count, 2);
        assert_eq!(doc.text(), "1=alice 2=bob");
    }

    #[test]
    fn replace_current_regex_backreference() {
        let mut doc = TextDocument::new("姓名: 张三");
        let mut hist = History::new();
        let mut sel = Selection {
            anchor: 0,
            head: doc.len_bytes(),
        };
        assert!(replace_current_with_search(
            &mut doc,
            &mut sel,
            &mut hist,
            r"姓名: (\S+)",
            "称呼: $1",
            SearchOptions {
                use_regex: true,
                ..Default::default()
            },
            t(0),
        ));
        assert_eq!(doc.text(), "称呼: 张三");
    }

    #[test]
    fn preserve_case_replacement() {
        let mut doc = TextDocument::new("Hello world HELLO hello");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);
        let count = replace_all_with_search(
            &mut doc,
            &mut sel,
            &mut hist,
            "hello",
            "hi",
            SearchOptions {
                case_sensitive: false,
                preserve_case: true,
                ..Default::default()
            },
            t(0),
        );
        assert_eq!(count, 3);
        assert_eq!(doc.text(), "Hi world HI hi");
        hist.undo(&mut doc);
        assert_eq!(doc.text(), "Hello world HELLO hello");
    }

    #[test]
    fn unicode_lowercase_matching() {
        // 大写德语 sharp s 等 Unicode 小写展开：ß ↔ SS
        let doc = TextDocument::new("straße STRASSE");
        let hits = find_all_with_options(&doc, "strasse", false);
        assert_eq!(hits.len(), 1);
        assert_eq!(doc.text_slice(hits[0].clone()), "STRASSE");
        let hits = find_all_with_options(&doc, "straße", false);
        assert_eq!(hits.len(), 1);
        assert_eq!(doc.text_slice(hits[0].clone()), "straße");
    }

    #[test]
    fn scope_limits_find_and_replace() {
        let doc = TextDocument::new("甲乙甲\n正文甲\n甲");
        // 作用域限定在首行（甲=0..3，乙=3..6，甲=6..9；换行 9）
        let scoped = find_all_with_search(
            &doc,
            "甲",
            SearchOptions {
                scope: Some(0..9),
                ..Default::default()
            },
        );
        assert_eq!(scoped, vec![0..3, 6..9]);

        // 全字匹配跨作用域边界不算（边界外是字母时）
        let doc2 = TextDocument::new("cat cat");
        let scoped = find_all_with_search(
            &doc2,
            "cat",
            SearchOptions {
                whole_word: true,
                scope: Some(0..3),
                ..Default::default()
            },
        );
        assert_eq!(scoped, vec![0..3]);

        // 作用域内全部替换（作用域外不动）：甲乙甲=0..9，正文甲 从 10 起
        let mut doc = TextDocument::new("甲乙甲\n正文甲");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);
        let count = replace_all_with_search(
            &mut doc,
            &mut sel,
            &mut hist,
            "甲",
            "丙",
            SearchOptions {
                scope: Some(0..9),
                ..Default::default()
            },
            t(0),
        );
        assert_eq!(count, 2);
        assert_eq!(doc.text(), "丙乙丙\n正文甲");
    }
}
