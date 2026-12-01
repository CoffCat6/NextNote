//! 文本 diff：行级差异（similar 的 unified/inline 语义封装）。

use similar::{ChangeTag, TextDiff};

/// 一行差异。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub tag: DiffTag,
    /// 行内容（不含换行）。
    pub text: String,
    /// 新 / 旧文本中的行号（0 起；上下文行取新文本行号）。
    pub line: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffTag {
    Equal,
    Insert,
    Delete,
}

/// 统计摘要。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiffSummary {
    pub equal: usize,
    pub inserted: usize,
    pub deleted: usize,
}

/// 行级 diff（similar 默认启发式，等价于 git diff 行为）。
pub fn diff_lines(old: &str, new: &str) -> Vec<DiffLine> {
    let diff = TextDiff::from_lines(old, new);
    let mut out = Vec::new();
    let mut new_line = 0;
    let mut old_line = 0;
    for change in diff.iter_all_changes() {
        let tag = match change.tag() {
            ChangeTag::Equal => DiffTag::Equal,
            ChangeTag::Insert => DiffTag::Insert,
            ChangeTag::Delete => DiffTag::Delete,
        };
        let line = match tag {
            DiffTag::Equal => {
                let current = new_line;
                old_line += 1;
                new_line += 1;
                current
            }
            DiffTag::Insert => {
                let current = new_line;
                new_line += 1;
                current
            }
            DiffTag::Delete => {
                let current = old_line;
                old_line += 1;
                current
            }
        };
        out.push(DiffLine {
            tag,
            text: change.value().trim_end_matches('\n').to_string(),
            line,
        });
    }
    out
}

/// 摘要统计。
pub fn summarize(lines: &[DiffLine]) -> DiffSummary {
    let mut summary = DiffSummary::default();
    for line in lines {
        match line.tag {
            DiffTag::Equal => summary.equal += 1,
            DiffTag::Insert => summary.inserted += 1,
            DiffTag::Delete => summary.deleted += 1,
        }
    }
    summary
}

/// unified diff 文本（带 @@ 变更块头）。
pub fn unified_diff(old_label: &str, new_label: &str, old: &str, new: &str) -> String {
    let diff = TextDiff::from_lines(old, new);
    let mut out = format!("--- {old_label}\n+++ {new_label}\n");
    for group in diff.grouped_ops(3) {
        let (old_start, old_len, new_start, new_len) = group_bounds(&group);
        out.push_str(&format!(
            "@@ -{},{} +{},{} @@\n",
            old_start + 1,
            old_len,
            new_start + 1,
            new_len
        ));
        for op in group {
            for change in diff.iter_changes(&op) {
                let sign = match change.tag() {
                    ChangeTag::Equal => ' ',
                    ChangeTag::Delete => '-',
                    ChangeTag::Insert => '+',
                };
                out.push(sign);
                out.push_str(change.value());
                if !change.value().ends_with('\n') {
                    out.push('\n');
                }
            }
        }
    }
    out
}

fn group_bounds(group: &[similar::DiffOp]) -> (usize, usize, usize, usize) {
    let mut old_start = usize::MAX;
    let mut old_end = 0usize;
    let mut new_start = usize::MAX;
    let mut new_end = 0usize;
    for op in group {
        let old_range = op.old_range();
        old_start = old_start.min(old_range.start);
        old_end = old_end.max(old_range.end);
        let new_range = op.new_range();
        new_start = new_start.min(new_range.start);
        new_end = new_end.max(new_range.end);
    }
    let old_start = if old_start == usize::MAX {
        0
    } else {
        old_start
    };
    let new_start = if new_start == usize::MAX {
        0
    } else {
        new_start
    };
    (
        old_start,
        old_end.saturating_sub(old_start),
        new_start,
        new_end.saturating_sub(new_start),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_lines_basic() {
        let lines = diff_lines("a\nb\nc", "a\nx\nc");
        let inserted: Vec<&str> = lines
            .iter()
            .filter(|l| l.tag == DiffTag::Insert)
            .map(|l| l.text.as_str())
            .collect();
        let deleted: Vec<&str> = lines
            .iter()
            .filter(|l| l.tag == DiffTag::Delete)
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(inserted, vec!["x"]);
        assert_eq!(deleted, vec!["b"]);
        let summary = summarize(&lines);
        assert_eq!(summary.equal, 2);
        assert_eq!(summary.inserted, 1);
        assert_eq!(summary.deleted, 1);
    }

    #[test]
    fn diff_identical_and_empty() {
        let lines = diff_lines("same\nsame", "same\nsame");
        assert!(lines.iter().all(|l| l.tag == DiffTag::Equal));
        let lines = diff_lines("", "new\nlines");
        assert_eq!(summarize(&lines).inserted, 2);
        assert_eq!(summarize(&lines).deleted, 0);
    }

    #[test]
    fn diff_line_numbers_track_new_text() {
        // "a\nb\nc" -> "a\nc"：删除 b（旧行号 1）
        let lines = diff_lines("a\nb\nc", "a\nc");
        let deleted = lines.iter().find(|l| l.tag == DiffTag::Delete).unwrap();
        assert_eq!(deleted.line, 1);
        let equals: Vec<usize> = lines
            .iter()
            .filter(|l| l.tag == DiffTag::Equal)
            .map(|l| l.line)
            .collect();
        assert_eq!(equals, vec![0, 1], "上下文行按新文本行号");
    }

    #[test]
    fn unified_diff_contains_headers() {
        let out = unified_diff("old", "new", "a\nb", "a\nx");
        assert!(out.starts_with("--- old\n+++ new\n"));
        assert!(out.contains("@@"));
        assert!(out.contains("-b"));
        assert!(out.contains("+x"));
        // 相同文本没有变更块
        let out = unified_diff("a", "a", "same", "same");
        assert_eq!(out, "--- a\n+++ a\n");
    }
}
