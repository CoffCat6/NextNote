//! 代码折叠：缩进折叠区间 + 已折叠集合 + 每条逻辑行是否隐藏。
//!
//! 折叠范围用「缩进」判定（与 VS Code 的 indentation folding 一致），
//! 不依赖语法解析：某行之后的非空行缩进更深，就把这些更深缩进的行折起来；
//! 遇到缩进 <= 起始行的非空行即结束（中间的空行属于折叠区）。

use std::collections::HashSet;

use nn_core::TextDocument;

/// 一个可折叠区间（逻辑行，`end` 含）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FoldRange {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Default)]
pub(crate) struct FoldState {
    epoch: u64,
    ranges: Vec<FoldRange>,
    /// 已折叠区间的起始行。
    folded: HashSet<usize>,
    /// 每个逻辑行是否被折叠隐藏（折叠起始行本身不隐藏）。
    hidden: Vec<bool>,
}

impl FoldState {
    /// 文档修订 / 行数变化时重算区间；返回隐藏状态是否改变。
    pub(crate) fn ensure(&mut self, doc: &TextDocument, tab_width: usize) -> bool {
        if self.epoch == doc.edit_epoch() && self.hidden.len() == doc.line_count() {
            return false;
        }
        let previous = std::mem::take(&mut self.hidden);
        self.ranges = compute_ranges(doc, tab_width);
        self.folded
            .retain(|start| self.ranges.iter().any(|range| range.start == *start));
        self.rebuild_hidden(doc.line_count());
        self.epoch = doc.edit_epoch();
        self.hidden != previous
    }

    fn rebuild_hidden(&mut self, line_count: usize) {
        self.hidden = vec![false; line_count];
        for start in &self.folded {
            if let Some(range) = self.ranges.iter().find(|range| range.start == *start) {
                let end = range.end.min(line_count.saturating_sub(1));
                for slot in self.hidden.iter_mut().take(end + 1).skip(start + 1) {
                    *slot = true;
                }
            }
        }
    }

    pub(crate) fn hidden(&self) -> &[bool] {
        &self.hidden
    }

    #[cfg(test)]
    pub(crate) fn is_hidden(&self, line: usize) -> bool {
        self.hidden.get(line).copied().unwrap_or(false)
    }

    pub(crate) fn is_folded(&self, start: usize) -> bool {
        self.folded.contains(&start)
    }

    /// 该行是否是一个折叠区间的起点。
    pub(crate) fn start_at(&self, line: usize) -> Option<FoldRange> {
        self.ranges
            .iter()
            .find(|range| range.start == line)
            .copied()
    }

    pub(crate) fn folded_count(&self) -> usize {
        self.folded.len()
    }

    pub(crate) fn hidden_count(&self) -> usize {
        self.hidden.iter().filter(|hidden| **hidden).count()
    }

    /// 切换指定起始行的折叠；不是折叠起点时返回 false。
    pub(crate) fn toggle(&mut self, start: usize, line_count: usize) -> bool {
        if self.start_at(start).is_none() {
            return false;
        }
        if !self.folded.insert(start) {
            self.folded.remove(&start);
        }
        self.rebuild_hidden(line_count);
        true
    }

    /// 折叠光标所在行：优先该行自身的折叠区间，否则折其所在的最内层区间。
    pub(crate) fn fold_at(&mut self, line: usize, line_count: usize) -> bool {
        let Some(range) = self.range_to_fold(line) else {
            return false;
        };
        self.folded.insert(range.start);
        self.rebuild_hidden(line_count);
        true
    }

    /// 展开光标所在行：所在的最内层**已折叠**区间。
    pub(crate) fn unfold_at(&mut self, line: usize, line_count: usize) -> bool {
        let Some(start) = self
            .ranges
            .iter()
            .filter(|range| {
                range.start <= line && line <= range.end && self.folded.contains(&range.start)
            })
            .map(|range| range.start)
            .max()
        else {
            return false;
        };
        self.folded.remove(&start);
        self.rebuild_hidden(line_count);
        true
    }

    /// 光标移入折叠区时自动展开（否则光标不可见）。
    pub(crate) fn unfold_containing(&mut self, line: usize, line_count: usize) -> bool {
        let Some(start) = self
            .ranges
            .iter()
            .filter(|range| {
                range.start < line && line <= range.end && self.folded.contains(&range.start)
            })
            .map(|range| range.start)
            .max()
        else {
            return false;
        };
        self.folded.remove(&start);
        self.rebuild_hidden(line_count);
        true
    }

    fn range_to_fold(&self, line: usize) -> Option<FoldRange> {
        if let Some(range) = self.start_at(line) {
            return Some(range);
        }
        self.ranges
            .iter()
            .filter(|range| range.start < line && line <= range.end)
            .max_by_key(|range| range.start)
            .copied()
    }

    pub(crate) fn fold_all(&mut self, line_count: usize) {
        self.folded = self.ranges.iter().map(|range| range.start).collect();
        self.rebuild_hidden(line_count);
    }

    pub(crate) fn unfold_all(&mut self, line_count: usize) {
        self.folded.clear();
        self.rebuild_hidden(line_count);
    }
}

/// 缩进折叠区间（单次线性扫描，用缩进栈配对）。
fn compute_ranges(doc: &TextDocument, tab_width: usize) -> Vec<FoldRange> {
    let line_count = doc.line_count();
    let mut ranges = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new(); // (缩进, 起始行)
    let mut last_nonblank: Option<usize> = None;
    for line in 0..line_count {
        let text = doc.text_slice(doc.line_start(line)..doc.line_end(line));
        if text.trim().is_empty() {
            continue;
        }
        let indent = indent_of(&text, tab_width);
        while let Some(&(open_indent, start)) = stack.last() {
            if indent <= open_indent {
                stack.pop();
                if let Some(end) = last_nonblank
                    && end > start
                {
                    ranges.push(FoldRange { start, end });
                }
            } else {
                break;
            }
        }
        stack.push((indent, line));
        last_nonblank = Some(line);
    }
    for (_, start) in stack {
        if let Some(end) = last_nonblank
            && end > start
        {
            ranges.push(FoldRange { start, end });
        }
    }
    ranges.sort_by_key(|range| range.start);
    ranges
}

/// 行首缩进的视觉列数（Tab 按配置宽度展开）。
fn indent_of(text: &str, tab_width: usize) -> usize {
    let mut columns = 0;
    for ch in text.chars() {
        match ch {
            ' ' => columns += 1,
            '\t' => columns += tab_width.max(1),
            _ => break,
        }
    }
    columns
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ranges(text: &str, tab_width: usize) -> Vec<FoldRange> {
        let doc = TextDocument::new(text);
        compute_ranges(&doc, tab_width)
    }

    #[test]
    fn folds_indented_blocks_and_skips_blank_lines() {
        let text = "fn a() {\n    x\n\n    y\n}\nnext\n";
        // 缩进折叠不把同缩进的收尾行（如 `}`）算进折叠区
        assert_eq!(ranges(text, 4), vec![FoldRange { start: 0, end: 3 }]);
        // 只有一行正文也可以折叠（收起这一行）
        assert_eq!(
            ranges("a\n  b\nc\n", 4),
            vec![FoldRange { start: 0, end: 1 }]
        );
        // 缩进相同的行不折叠
        assert!(ranges("a\nb\nc\n", 4).is_empty());
    }

    #[test]
    fn nested_blocks_each_get_a_range() {
        let text = "root\n  child\n    grand\n  sibling\ntail\n";
        let ranges = ranges(text, 4);
        assert!(
            ranges.contains(&FoldRange { start: 0, end: 3 }),
            "{ranges:?}"
        );
        assert!(
            ranges.contains(&FoldRange { start: 1, end: 2 }),
            "{ranges:?}"
        );
        assert!(
            !ranges.contains(&FoldRange { start: 3, end: 4 }),
            "sibling 后没有更深缩进"
        );
    }

    #[test]
    fn tabs_use_configured_width() {
        let text = "a\n\tb\n\t\tc\nd\n";
        let ranges = ranges(text, 4);
        assert_eq!(
            ranges,
            vec![
                FoldRange { start: 0, end: 2 },
                FoldRange { start: 1, end: 2 }
            ],
            "内层缩进也应可折叠"
        );
    }

    #[test]
    fn folding_hides_body_but_not_the_opening_line() {
        let doc = TextDocument::new("a\n  b\n  c\nd\n");
        let mut folds = FoldState::default();
        folds.ensure(&doc, 4);
        assert!(folds.start_at(0).is_some());
        assert!(folds.toggle(0, doc.line_count()));
        assert!(!folds.is_hidden(0), "起始行保持可见");
        assert!(folds.is_hidden(1) && folds.is_hidden(2));
        assert_eq!(folds.hidden_count(), 2);
        assert!(folds.unfold_at(1, doc.line_count()));
        assert_eq!(folds.hidden_count(), 0);
    }

    #[test]
    fn fold_at_picks_innermost_containing_range() {
        let doc = TextDocument::new("root\n  child\n    grand\n  sibling\ntail\n");
        let mut folds = FoldState::default();
        folds.ensure(&doc, 4);
        // 光标在第 3 行（sibling）：折其所在的最外层 root 区间
        assert!(folds.fold_at(3, doc.line_count()));
        assert!(folds.is_folded(0));
        assert!(folds.is_hidden(3));
        // 光标进入隐藏行时自动展开
        assert!(folds.unfold_containing(2, doc.line_count()));
        assert_eq!(folds.hidden_count(), 0);
    }

    #[test]
    fn fold_all_and_unfold_all() {
        let doc = TextDocument::new("a\n  b\n  c\nd\n  e\n  f\ng\n");
        let mut folds = FoldState::default();
        folds.ensure(&doc, 4);
        folds.fold_all(doc.line_count());
        assert_eq!(folds.folded_count(), 2);
        assert_eq!(folds.hidden_count(), 4);
        folds.unfold_all(doc.line_count());
        assert_eq!(folds.hidden_count(), 0);
    }

    #[test]
    fn edit_recomputes_and_drops_stale_folded_starts() {
        let mut doc = TextDocument::new("a\n  b\n  c\nd\n");
        let mut folds = FoldState::default();
        folds.ensure(&doc, 4);
        folds.toggle(0, doc.line_count());
        // 在开头插入一行：原折叠起点 0 变成普通行，折叠集合应被清理
        doc.insert(0, "header\n");
        folds.ensure(&doc, 4);
        assert_eq!(folds.hidden_count(), 0, "旧起点已不是折叠区间");
    }
}
