//! Sticky scroll（纯逻辑）：给出当前视口首行所嵌套的祖先行，供渲染层钉在顶部。
//!
//! 采用缩进启发式（与代码折叠一致，不依赖语法解析）：从视口首行向上找
//! 「缩进更浅」的最近行，逐级回溯，最多 `max` 条，外层在前。

use nn_core::TextDocument;

fn indent_of(doc: &TextDocument, line: usize) -> usize {
    doc.text_slice(doc.line_start(line)..doc.line_end(line))
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .count()
}

fn is_blank(doc: &TextDocument, line: usize) -> bool {
    doc.text_slice(doc.line_start(line)..doc.line_end(line))
        .trim()
        .is_empty()
}

/// 视口首行 `top_line` 的外层祖先行（外层→内层，最多 `max` 条）。
pub fn sticky_lines(doc: &TextDocument, top_line: usize, max: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let count = doc.line_count();
    if max == 0 || count == 0 {
        return out;
    }
    let top = top_line.min(count - 1);
    if is_blank(doc, top) {
        return out;
    }
    let mut current = indent_of(doc, top);
    let mut line = top;
    while line > 0 && out.len() < max {
        line -= 1;
        if is_blank(doc, line) {
            continue;
        }
        let ind = indent_of(doc, line);
        if ind < current {
            out.push(line);
            current = ind;
            if ind == 0 {
                break;
            }
        }
    }
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_enclosing_ancestors_outer_first() {
        let doc = TextDocument::new("a\n  b\n    c\n      d\n");
        // 首行 d(第 3 行) 的祖先：c(2,indent4) → b(1,indent2) → a(0,indent0)
        let sticky = sticky_lines(&doc, 3, 4);
        assert_eq!(sticky, vec![0, 1, 2]);
    }

    #[test]
    fn caps_and_ignores_blank_lines() {
        let doc = TextDocument::new("a\n\n  b\n\n    c\n");
        // c(4) 祖先：b(2) → a(0)
        let sticky = sticky_lines(&doc, 4, 4);
        assert_eq!(sticky, vec![0, 2]);
        // 上限
        assert_eq!(sticky_lines(&doc, 4, 1), vec![2]);
    }

    #[test]
    fn top_line_has_no_sticky() {
        let doc = TextDocument::new("a\n  b\n");
        assert!(sticky_lines(&doc, 0, 4).is_empty());
    }
}
