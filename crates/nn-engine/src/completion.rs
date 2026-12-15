//! 轻量文档词补全（非 LSP）：基于当前文档词表，按前缀给出候选，频次优先。

use std::collections::HashMap;

use nn_core::TextDocument;

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// 光标前（同一行）标识符前缀：返回（前缀起点字节, 前缀）。
pub fn word_prefix(doc: &TextDocument, offset: usize) -> Option<(usize, String)> {
    let offset = offset.min(doc.len_bytes());
    let line = doc.line_of(offset);
    let start = doc.line_start(line);
    let text = doc.text_slice(start..offset);
    let prefix: String = text
        .chars()
        .rev()
        .take_while(|c| is_word_char(*c))
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    if prefix.is_empty() {
        None
    } else {
        Some((offset - prefix.len(), prefix))
    }
}

/// 文档词表（长度 ≥ `min_len`），按出现频次降序、再按长度/字典序稳定。
pub fn document_words(doc: &TextDocument, min_len: usize) -> Vec<(String, usize)> {
    let text = doc.text();
    let mut freq: HashMap<String, usize> = HashMap::new();
    for word in text.split(|c: char| !is_word_char(c)) {
        if word.chars().count() >= min_len {
            *freq.entry(word.to_string()).or_default() += 1;
        }
    }
    let mut out: Vec<(String, usize)> = freq.into_iter().collect();
    out.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then(a.0.len().cmp(&b.0.len()))
            .then(a.0.cmp(&b.0))
    });
    out
}

/// 前缀补全候选（排除前缀本身），最多 `limit` 条。
pub fn complete(doc: &TextDocument, offset: usize, limit: usize) -> Vec<String> {
    let Some((_start, prefix)) = word_prefix(doc, offset) else {
        return Vec::new();
    };
    document_words(doc, 2)
        .into_iter()
        .filter(|(word, _)| word.starts_with(&prefix) && word != &prefix)
        .map(|(word, _)| word)
        .take(limit)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_is_identifier_before_cursor() {
        let doc = TextDocument::new("let hello");
        // 光标在 hello 末尾
        let (start, prefix) = word_prefix(&doc, doc.len_bytes()).expect("prefix");
        assert_eq!(prefix, "hello");
        assert_eq!(&doc.text_slice(start..doc.len_bytes()), "hello");
        // 空格后无前缀
        assert!(word_prefix(&doc, 4).is_none());
    }

    #[test]
    fn completes_by_prefix_and_excludes_self() {
        let doc = TextDocument::new("helper hello hel");
        let items = complete(&doc, doc.len_bytes(), 10);
        assert!(items.contains(&"helper".to_string()));
        assert!(items.contains(&"hello".to_string()));
        assert!(!items.contains(&"hel".to_string()), "排除前缀本身");
        // 空格后无前缀
        let doc2 = TextDocument::new("helper ");
        assert!(complete(&doc2, doc2.len_bytes(), 10).is_empty());
    }

    #[test]
    fn document_words_are_frequency_ordered() {
        let doc = TextDocument::new("abc abcd abc abcd abc");
        let words = document_words(&doc, 2);
        assert_eq!(words[0].0, "abc");
        assert_eq!(words[0].1, 3);
    }
}
