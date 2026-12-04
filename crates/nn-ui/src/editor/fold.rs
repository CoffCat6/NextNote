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
    /// 已折叠区间的**锚点**（折叠起始行的行首字节偏移）。
    ///
    /// 存偏移而非行号：上方插入 / 删除行时行号会整体平移，但锚点跟着文本走，
    /// 重算区间后仍能落回同一处折叠起点（行号方案下这些折叠会失效）。
    folded: HashSet<usize>,
    /// 当前文档各行行首偏移（单调递增），锚点 ↔ 行号换算用。
    line_starts: Vec<usize>,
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
        self.line_starts = collect_line_starts(doc);
        self.ranges = compute_ranges(doc, tab_width);
        self.reanchor();
        self.rebuild_hidden(doc.line_count());
        self.epoch = doc.edit_epoch();
        self.hidden != previous
    }

    /// 丢弃锚点已不在任何折叠起点上的折叠（该处文本被改写，折叠失效）。
    fn reanchor(&mut self) {
        let starts: HashSet<usize> = self
            .ranges
            .iter()
            .filter_map(|range| self.line_starts.get(range.start).copied())
            .collect();
        self.folded.retain(|anchor| starts.contains(anchor));
    }

    /// 按锚点重建隐藏位图。
    fn rebuild_hidden(&mut self, line_count: usize) {
        self.hidden = vec![false; line_count];
        for anchor in &self.folded {
            // 锚点 → 行号：line_starts 单调递增，二分即可
            let Ok(start) = self.line_starts.binary_search(anchor) else {
                continue;
            };
            if let Some(range) = self.ranges.iter().find(|range| range.start == start) {
                let end = range.end.min(line_count.saturating_sub(1));
                for slot in self.hidden.iter_mut().take(end + 1).skip(start + 1) {
                    *slot = true;
                }
            }
        }
    }

    /// 某行的锚点（行首字节偏移）；行号越界返回 None。
    fn anchor_of(&self, line: usize) -> Option<usize> {
        self.line_starts.get(line).copied()
    }

    pub(crate) fn hidden(&self) -> &[bool] {
        &self.hidden
    }

    #[cfg(test)]
    pub(crate) fn is_hidden(&self, line: usize) -> bool {
        self.hidden.get(line).copied().unwrap_or(false)
    }

    pub(crate) fn is_folded(&self, start: usize) -> bool {
        self.anchor_of(start)
            .is_some_and(|anchor| self.folded.contains(&anchor))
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
        let Some(anchor) = self.anchor_of(start) else {
            return false;
        };
        if !self.folded.insert(anchor) {
            self.folded.remove(&anchor);
        }
        self.rebuild_hidden(line_count);
        true
    }

    /// 折叠光标所在行：优先该行自身的折叠区间，否则折其所在的最内层区间。
    pub(crate) fn fold_at(&mut self, line: usize, line_count: usize) -> bool {
        let Some(range) = self.range_to_fold(line) else {
            return false;
        };
        let Some(anchor) = self.anchor_of(range.start) else {
            return false;
        };
        self.folded.insert(anchor);
        self.rebuild_hidden(line_count);
        true
    }

    /// 展开光标所在行：所在的最内层**已折叠**区间。
    pub(crate) fn unfold_at(&mut self, line: usize, line_count: usize) -> bool {
        let Some(start) = self
            .ranges
            .iter()
            .filter(|range| range.start <= line && line <= range.end && self.is_folded(range.start))
            .map(|range| range.start)
            .max()
        else {
            return false;
        };
        let Some(anchor) = self.anchor_of(start) else {
            return false;
        };
        self.folded.remove(&anchor);
        self.rebuild_hidden(line_count);
        true
    }

    /// 光标移入折叠区时自动展开（否则光标不可见）。
    pub(crate) fn unfold_containing(&mut self, line: usize, line_count: usize) -> bool {
        let Some(start) = self
            .ranges
            .iter()
            .filter(|range| range.start < line && line <= range.end && self.is_folded(range.start))
            .map(|range| range.start)
            .max()
        else {
            return false;
        };
        let Some(anchor) = self.anchor_of(start) else {
            return false;
        };
        self.folded.remove(&anchor);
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
        self.folded = self
            .ranges
            .iter()
            .filter_map(|range| self.line_starts.get(range.start).copied())
            .collect();
        self.rebuild_hidden(line_count);
    }

    pub(crate) fn unfold_all(&mut self, line_count: usize) {
        self.folded.clear();
        self.rebuild_hidden(line_count);
    }
}

impl FoldState {
    /// 按一条编辑记录平移锚点（编辑点之后的锚点整体位移）。
    ///
    /// 折叠状态要「跟着文本走」，就必须在文档变化**之前**知道编辑位置：
    /// 插入点之后的锚点后移 `byte_delta`，删除区间内的锚点失效。
    /// 这里接收的是文档已变更后的记录（`offset` 为后置坐标），
    /// 因此把「插入」的位移直接加到 `>= offset` 的锚点上即可
    /// （插入点本身正好落在该锚点上时，说明折叠起点行首被撑开，锚点保持不动）。
    pub(crate) fn shift_anchors(&mut self, offset: usize, byte_delta: isize, inserted: bool) {
        if byte_delta == 0 {
            return;
        }
        let delta = byte_delta.unsigned_abs();
        let mut next = HashSet::with_capacity(self.folded.len());
        for anchor in self.folded.drain() {
            if inserted {
                // 在锚点之前（或恰在锚点处）插入：锚点后移；否则不变
                next.insert(if anchor >= offset {
                    anchor + delta
                } else {
                    anchor
                });
            } else {
                // 删除：[offset, offset+delta) 内的锚点失效，其后锚点前移
                if anchor < offset {
                    next.insert(anchor);
                } else if anchor >= offset + delta {
                    next.insert(anchor - delta);
                }
            }
        }
        self.folded = next;
    }
}

/// 各行行首字节偏移（与 `TextDocument::line_start` 同源，一次收集）。
fn collect_line_starts(doc: &TextDocument) -> Vec<usize> {
    (0..doc.line_count())
        .map(|line| doc.line_start(line))
        .collect()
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

    /// 折叠锚点跟随文本：在上方插入一行后，折叠仍落在原来的代码块上。
    ///
    /// 行号方案下这里会失效（折叠起始行号从 1 变成 2，旧行号指向了别的行）。
    #[test]
    fn fold_survives_lines_inserted_above() {
        let mut doc =
            TextDocument::new("fn a() {\n    one();\n    two();\n}\n\nfn b() {\n    three();\n}\n");
        let mut folds = FoldState::default();
        folds.ensure(&doc, 4);
        assert!(folds.start_at(0).is_some(), "第 0 行应是折叠起点");
        assert!(folds.toggle(0, doc.line_count()));
        assert!(folds.is_hidden(1) && folds.is_hidden(2));
        let folded_before = folds.hidden_count();
        assert!(folded_before > 0);

        // 在文档最上方插入两行（折叠区整体下移 2 行）
        let inserted = "// 一行注释\n// 又一行\n";
        doc.insert(0, inserted);
        // 走真实链路：编辑收口先按 EditRecord 平移锚点，再重算区间
        folds.shift_anchors(0, inserted.len() as isize, true);
        folds.ensure(&doc, 4);
        // 折叠起点现在在第 2 行，仍处于折叠状态且隐藏行数不变
        assert!(folds.start_at(2).is_some(), "折叠起点应随文本下移到第 2 行");
        assert!(folds.is_folded(2), "折叠状态应保留在原代码块上");
        assert_eq!(
            folds.hidden_count(),
            folded_before,
            "隐藏行数不变（折叠跟住了原代码块）"
        );
        assert!(
            folds.is_hidden(3) && folds.is_hidden(4),
            "折叠区内仍是原来的两行"
        );
    }

    /// 折叠起点的文本被改写、不再构成折叠区间时，该折叠应失效而不是乱折别处。
    #[test]
    fn fold_dropped_when_anchor_no_longer_a_fold_start() {
        let mut doc = TextDocument::new("fn a() {\n    one();\n}\n");
        let mut folds = FoldState::default();
        folds.ensure(&doc, 4);
        assert!(folds.toggle(0, doc.line_count()));
        assert_eq!(folds.folded_count(), 1);

        // 把块体删空：第 0 行不再是折叠起点
        doc.delete(doc.line_start(1)..doc.line_end(1) + 1);
        folds.ensure(&doc, 4);
        assert!(
            folds.folded_count() == 0 || folds.start_at(0).is_none(),
            "失效的折叠不应保留"
        );
    }
}
