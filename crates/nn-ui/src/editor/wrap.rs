//! 软换行布局表：每个逻辑行占几个视觉行 + 视觉行前缀和。
//!
//! 渲染、滚动、会话恢复都只依赖这里的映射：
//! * `line_start_row(line)`：该逻辑行第一个视觉行的全局行号
//! * `row_to_line(row)`：全局视觉行 → (逻辑行, 行内视觉行)
//! * `total_rows()`：内容总视觉行数（滚动上限 / 滚动条用）
//!
//! 关闭软换行时不分配任何表，映射退化为恒等（一行一视觉行）。

/// 每个逻辑行的视觉行数上限（防止超长行把 u32 撑爆；实际很少超过 1000）。
const MAX_ROWS_PER_LINE: u32 = 100_000;

/// 一行前导空白的可视列数：空格 +1，Tab 跳到下一个 `tab_width` 整数倍，遇非空白停止。
pub(crate) fn leading_indent_cols(text: &str, tab_width: usize) -> usize {
    let tab = tab_width.max(1);
    let mut col = 0;
    for ch in text.chars() {
        match ch {
            ' ' => col += 1,
            '\t' => col += tab - (col % tab),
            _ => break,
        }
    }
    col
}

/// 悬挂缩进的续行右移像素。
///
/// 关闭、或该行没有前导空白时返回 0。上限为可用宽度的 40%，避免极端缩进把折行
/// 宽度挤没；`char_width` 为单个等宽字符的实测宽度。
pub(crate) fn continuation_indent(
    enabled: bool,
    text: &str,
    tab_width: usize,
    char_width: f32,
    wrap_width: f32,
) -> f32 {
    if !enabled {
        return 0.0;
    }
    let cols = leading_indent_cols(text, tab_width);
    if cols == 0 {
        return 0.0;
    }
    let indent = cols as f32 * char_width;
    indent.min((wrap_width * 0.4).max(0.0))
}

#[derive(Debug, Default)]
pub(crate) struct WrapLayout {
    enabled: bool,
    /// 当前行高表对应的文本区宽度（缩放去抖期间仍保持旧宽度，保证行数一致）。
    width: f32,
    /// 每逻辑行的视觉行数（>= 1）；仅在 enabled 时非空。
    rows: Vec<u32>,
    /// 被代码折叠隐藏的逻辑行（视觉行数为 0）。
    hidden: Vec<bool>,
    /// `prefix[i]` = 第 i 行之前累计的视觉行数；长度 = rows.len() + 1。
    prefix: Vec<u64>,
    /// 需要整体重测（字体 / 换行开关 / 批量编辑 / 行数对不上）。
    full_stale: bool,
    /// 单条编辑的增量更新；多条编辑（撤销组 / 全部替换）退化为整体重测。
    pending_edit: Option<EditSpan>,
    /// 上一帧观察到的宽度：窗口连续缩放时先不测量，等宽度稳定一帧再做。
    observed_width: f32,
}

/// 一条编辑波及的行范围（后置坐标）与行数变化。
#[derive(Debug, Clone, Copy)]
pub(crate) struct EditSpan {
    pub first: usize,
    pub last: usize,
    pub line_delta: isize,
}

impl WrapLayout {
    /// 整表失效（字体 / 开关 / 批量编辑 / 重载）。
    pub(crate) fn invalidate_all(&mut self) {
        self.full_stale = true;
        self.pending_edit = None;
    }

    /// 记录一批编辑（撤销组 / 全部替换 / 多光标）的波及范围。
    ///
    /// 多个 `EditRecord` 合并成**一个**覆盖区：取最早波及行到最晚波及行，
    /// 行数变化累加。这样只需重测这一整段（通常远小于全文），
    /// 而不是像原先那样一遇到多条编辑就整表重测。
    ///
    /// 合并是安全的：`apply_edit` 只按「新行区间 + 净行数变化」做 splice，
    /// 区间外的旧测量结果本就未被触碰；区间内整段重测，正确性不依赖每条
    /// 编辑的精确边界。
    pub(crate) fn note_edits(&mut self, edits: impl Iterator<Item = (usize, usize, isize)>) {
        if !self.enabled || self.full_stale {
            return;
        }
        let mut merged: Option<EditSpan> = None;
        for (first, last, line_delta) in edits {
            merged = Some(match merged {
                None => EditSpan {
                    first,
                    last,
                    line_delta,
                },
                Some(span) => EditSpan {
                    first: span.first.min(first),
                    last: span.last.max(last),
                    line_delta: span.line_delta + line_delta,
                },
            });
        }
        let Some(span) = merged else {
            return;
        };
        // 与上一帧遗留的待处理区间再合并（同一次刷新里可能分多批到达）
        self.pending_edit = Some(match self.pending_edit {
            None => span,
            Some(previous) => EditSpan {
                first: previous.first.min(span.first),
                last: previous.last.max(span.last),
                line_delta: previous.line_delta + span.line_delta,
            },
        });
    }

    pub(crate) fn take_pending_edit(&mut self) -> Option<EditSpan> {
        self.pending_edit.take()
    }

    pub(crate) fn rows_len(&self) -> usize {
        self.rows.len()
    }

    pub(crate) fn is_enabled(&self) -> bool {
        self.enabled
    }

    #[cfg(test)]
    pub(crate) fn rows_in_line(&self, line: usize) -> u32 {
        if self.is_hidden(line) {
            0
        } else {
            self.rows.get(line).copied().unwrap_or(1)
        }
    }

    pub(crate) fn is_full_stale(&self) -> bool {
        self.full_stale
    }

    pub(crate) fn has_pending_edit(&self) -> bool {
        self.pending_edit.is_some()
    }

    /// 窗口缩放去抖：返回 true 表示宽度已稳定（连续变化时先返回 false）。
    pub(crate) fn width_stable(&mut self, width: f32) -> bool {
        let stable = (self.observed_width - width).abs() <= 0.5;
        self.observed_width = width;
        stable
    }

    /// 当前行高表对应的宽度（缩放去抖期间可能暂时落后于窗口宽度）。
    pub(crate) fn width(&self) -> f32 {
        self.width
    }

    /// 用每行的视觉行数重建前缀和（整体测量）。
    pub(crate) fn rebuild(&mut self, enabled: bool, width: f32, rows: Vec<u32>, hidden: &[bool]) {
        self.enabled = enabled;
        self.width = width;
        self.full_stale = false;
        self.pending_edit = None;
        self.rows = rows
            .into_iter()
            .map(|rows| rows.clamp(1, MAX_ROWS_PER_LINE))
            .collect();
        self.hidden = hidden.to_vec();
        self.rebuild_prefix();
    }

    /// 应用代码折叠的隐藏行（不重新测量折行）。
    pub(crate) fn set_hidden(&mut self, hidden: &[bool]) {
        if self.hidden == hidden {
            return;
        }
        self.hidden = hidden.to_vec();
        self.rebuild_prefix();
    }

    pub(crate) fn is_hidden(&self, line: usize) -> bool {
        self.hidden.get(line).copied().unwrap_or(false)
    }

    fn rebuild_prefix(&mut self) {
        self.prefix.clear();
        let count = self.rows.len().max(self.hidden.len());
        // 软换行关闭且没有折叠时保持恒等映射，不分配前缀表
        if !self.enabled && !self.hidden.iter().any(|hidden| *hidden) {
            return;
        }
        self.prefix.reserve(count + 1);
        self.prefix.push(0);
        for index in 0..count {
            let start = *self.prefix.last().unwrap();
            if self.hidden.get(index).copied().unwrap_or(false) {
                self.prefix.push(start);
            } else {
                let rows = self.rows.get(index).copied().unwrap_or(1).max(1);
                self.prefix.push(start + u64::from(rows));
            }
        }
    }

    /// 应用单条编辑：用实测的新行行数替换受影响旧行，保留其余行的测量结果。
    ///
    /// `measured` 是 `span.first..=span.last`（新行）的视觉行数；行数对不上
    /// （复杂批量编辑）时返回 false，由调用方整体重测。
    pub(crate) fn apply_edit(
        &mut self,
        span: EditSpan,
        measured: Vec<u32>,
        line_count: usize,
    ) -> bool {
        if !self.enabled || self.rows.is_empty() || self.full_stale {
            return false;
        }
        let new_count = span.last.saturating_sub(span.first) + 1;
        if new_count != measured.len() || span.first > self.rows.len() {
            self.invalidate_all();
            return false;
        }
        let old_count = (new_count as isize - span.line_delta).max(0) as usize;
        let start = span.first.min(self.rows.len());
        let end = (start + old_count).min(self.rows.len());
        self.rows.splice(start..end, measured);
        if self.rows.len() != line_count {
            self.invalidate_all();
            return false;
        }
        self.rebuild_prefix();
        true
    }

    /// 布局是否已就绪：关闭时恒为就绪；开启时必须已测量且行数对齐。
    pub(crate) fn ready(&self, enabled: bool, line_count: usize) -> bool {
        !enabled || (self.enabled && self.rows.len() == line_count)
    }

    pub(crate) fn line_start_row(&self, line: usize) -> u64 {
        if self.prefix.is_empty() {
            line as u64
        } else {
            self.prefix.get(line).copied().unwrap_or(0)
        }
    }

    pub(crate) fn total_rows(&self, line_count: usize) -> u64 {
        if self.prefix.is_empty() {
            return line_count as u64;
        }
        self.prefix.last().copied().unwrap_or(line_count as u64)
    }

    /// 全局视觉行 → (逻辑行, 行内视觉行)。
    ///
    /// 越界时钳到首 / 尾行，保证渲染与命中测试不会 panic。
    pub(crate) fn row_to_line(&self, row: u64, line_count: usize) -> (usize, u64) {
        if line_count == 0 {
            return (0, 0);
        }
        if self.prefix.is_empty() {
            return ((row as usize).min(line_count - 1), 0);
        }
        // 最大的 line 使 prefix[line] <= row
        let index = self.prefix.partition_point(|start| *start <= row);
        let count = self.rows.len().max(self.hidden.len()).max(1);
        let mut line = index.saturating_sub(1).min(count - 1);
        // 折叠隐藏行与前一个可见行共享起始行号：落到下一可见行
        while line < count && self.is_hidden(line) {
            line += 1;
        }
        if line >= count {
            line = (0..count)
                .rev()
                .find(|candidate| !self.is_hidden(*candidate))
                .unwrap_or(0);
        }
        let rows = self.rows.get(line).copied().unwrap_or(1).max(1);
        let row_in_line = row
            .saturating_sub(self.prefix[line])
            .min(u64::from(rows) - 1);
        (line, row_in_line)
    }

    /// 实测行数与缓存不一致时修正（粗体 / 斜体字宽与测量用的常规字形略有差异）。
    pub(crate) fn fix_row_count(&mut self, line: usize, rows: u32) {
        if !self.enabled || line >= self.rows.len() {
            return;
        }
        let rows = rows.clamp(1, MAX_ROWS_PER_LINE);
        if self.rows[line] == rows {
            return;
        }
        self.rows[line] = rows;
        for index in (line + 1)..self.prefix.len() {
            self.prefix[index] = self.prefix[index - 1] + u64::from(self.rows[index - 1]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(rows: &[u32]) -> WrapLayout {
        let mut wrap = WrapLayout::default();
        wrap.rebuild(true, 240.0, rows.to_vec(), &[]);
        wrap
    }

    #[test]
    fn disabled_layout_is_identity() {
        let mut wrap = WrapLayout::default();
        wrap.rebuild(false, 240.0, Vec::new(), &[]);
        assert_eq!(wrap.rows.len(), 0);
        assert_eq!(wrap.line_start_row(7), 7);
        assert_eq!(wrap.total_rows(10), 10);
        assert_eq!(wrap.row_to_line(7, 10), (7, 0));
        // 越界钳到末尾
        assert_eq!(wrap.row_to_line(999, 10), (9, 0));
        assert!(wrap.ready(false, 10));
    }

    #[test]
    fn prefix_and_row_mapping_span_wrapped_lines() {
        let wrap = layout(&[1, 3, 2, 1]);
        assert_eq!(wrap.total_rows(4), 7);
        assert_eq!(wrap.line_start_row(0), 0);
        assert_eq!(wrap.line_start_row(1), 1);
        assert_eq!(wrap.line_start_row(2), 4);
        assert_eq!(wrap.line_start_row(3), 6);
        assert_eq!(wrap.row_to_line(0, 4), (0, 0));
        assert_eq!(wrap.row_to_line(1, 4), (1, 0));
        assert_eq!(wrap.row_to_line(3, 4), (1, 2));
        assert_eq!(wrap.row_to_line(4, 4), (2, 0));
        assert_eq!(wrap.row_to_line(6, 4), (3, 0));
        assert_eq!(wrap.row_to_line(99, 4), (3, 0), "越界钳到最后一行");
    }

    #[test]
    fn rebuild_handles_empty_and_zero_rows() {
        let mut wrap = WrapLayout::default();
        wrap.rebuild(true, 200.0, vec![0, 2], &[]);
        assert_eq!(wrap.rows[0], 1, "零行也至少占一个视觉行");
        assert_eq!(wrap.total_rows(2), 3);
        assert_eq!(wrap.row_to_line(0, 2), (0, 0));
        assert_eq!(wrap.row_to_line(1, 2), (1, 0));
        // 空文档不 panic
        assert_eq!(wrap.row_to_line(0, 0), (0, 0));
    }

    #[test]
    fn incremental_edit_splices_rows_without_remeasuring_neighbours() {
        let mut wrap = layout(&[2, 3, 1, 4]);
        // 在第 1 行按 Enter：拆成两行，行数 +1
        assert!(wrap.apply_edit(
            EditSpan {
                first: 1,
                last: 2,
                line_delta: 1
            },
            vec![2, 1],
            5
        ));
        assert_eq!(wrap.rows, vec![2, 2, 1, 1, 4]);
        assert_eq!(wrap.total_rows(5), 10);
        // 删除第 0 行与第 1 行之间的换行：合并
        assert!(wrap.apply_edit(
            EditSpan {
                first: 0,
                last: 0,
                line_delta: -1
            },
            vec![3],
            4
        ));
        assert_eq!(wrap.rows, vec![3, 1, 1, 4]);
        // 普通输入（行数不变）
        assert!(wrap.apply_edit(
            EditSpan {
                first: 2,
                last: 2,
                line_delta: 0
            },
            vec![2],
            4
        ));
        assert_eq!(wrap.rows, vec![3, 1, 2, 4]);
        // 行数对不上时拒绝并标记整体失效
        assert!(!wrap.apply_edit(
            EditSpan {
                first: 0,
                last: 0,
                line_delta: 0
            },
            vec![1],
            99
        ));
        assert!(wrap.full_stale);
    }

    #[test]
    fn hidden_lines_are_skipped_in_row_mapping() {
        let mut wrap = WrapLayout::default();
        wrap.rebuild(false, 0.0, Vec::new(), &[false, true, true, false]);
        assert_eq!(wrap.total_rows(4), 2);
        assert_eq!(wrap.row_to_line(0, 4), (0, 0));
        assert_eq!(wrap.row_to_line(1, 4), (3, 0), "隐藏行不占视觉行");
        assert_eq!(wrap.line_start_row(1), 1);
        assert!(!wrap.is_hidden(0) && wrap.is_hidden(1));
        // 软换行 + 折叠：第 0 行 2 个视觉行，第 3 行 2 个视觉行
        wrap.rebuild(true, 100.0, vec![2, 2, 2, 2], &[false, true, true, false]);
        assert_eq!(wrap.total_rows(4), 4);
        assert_eq!(wrap.row_to_line(2, 4), (3, 0));
        assert_eq!(wrap.row_to_line(3, 4), (3, 1));
    }

    #[test]
    fn fixing_a_line_shifts_following_rows() {
        let mut wrap = layout(&[2, 1, 3, 1]);
        assert_eq!(wrap.line_start_row(2), 3);
        // 第 0 行实际是 4 行（测量偏差 2）
        wrap.fix_row_count(0, 4);
        assert_eq!(wrap.total_rows(4), 9);
        assert_eq!(wrap.line_start_row(1), 4);
        assert_eq!(wrap.line_start_row(2), 5);
        // 越界 / 未启用时修正是安全的空操作
        wrap.fix_row_count(99, 5);
        assert_eq!(wrap.total_rows(4), 9);
    }

    #[test]
    fn leading_indent_counts_spaces_and_tabs() {
        assert_eq!(leading_indent_cols("", 4), 0);
        assert_eq!(leading_indent_cols("    foo", 4), 4);
        assert_eq!(leading_indent_cols("\tfoo", 4), 4);
        assert_eq!(leading_indent_cols("  \tfoo", 4), 4, "Tab 补齐到下一档");
        assert_eq!(leading_indent_cols("\t\tfoo", 4), 8);
        assert_eq!(leading_indent_cols("foo", 4), 0);
        assert_eq!(leading_indent_cols("  foo  ", 4), 2, "只算前导空白");
    }

    #[test]
    fn continuation_indent_respects_toggle_and_cap() {
        // 关闭 / 无缩进 → 0
        assert_eq!(continuation_indent(false, "    x", 4, 8.0, 800.0), 0.0);
        assert_eq!(continuation_indent(true, "x", 4, 8.0, 800.0), 0.0);
        // 4 列 × 8px = 32px
        assert_eq!(continuation_indent(true, "    x", 4, 8.0, 800.0), 32.0);
        // 极端缩进被 40% 宽度上限钳制
        let capped = continuation_indent(true, "\t\t\t\t\t\tx", 8, 10.0, 120.0);
        assert_eq!(capped, 48.0, "120 * 0.4 = 48");
    }

    /// 多条编辑合并成一个区间：不再退化为整表重测，且 splice 结果正确。
    #[test]
    fn note_edits_merges_batch_into_single_span() {
        let mut wrap = layout(&[1, 1, 1, 1, 1, 1]);
        // 两条编辑：第 1 行改（无行数变化）、第 4 行插入一行换行
        // （EditRecord 的行号是后置坐标：插入后波及行为 4..=5）
        wrap.note_edits([(1usize, 1usize, 0isize), (4, 5, 1)].into_iter());
        assert!(wrap.has_pending_edit(), "应记录待处理区间");
        assert!(!wrap.is_full_stale(), "不应整表失效");

        let span = wrap.take_pending_edit().expect("待处理区间");
        assert_eq!(span.first, 1, "起点取最早波及行");
        assert_eq!(span.last, 5, "终点取最晚波及行");
        assert_eq!(span.line_delta, 1, "净行数变化累加");

        // 合并区间在新文档中是 1..=5 共 5 行（旧文档对应 4 行），全为单视觉行
        let applied = wrap.apply_edit(span, vec![1, 1, 1, 1, 1], 7);
        assert!(applied, "合并区间应能增量应用");
        assert_eq!(wrap.rows_len(), 7, "总行数 = 原 6 + 净增 1");
        assert_eq!(wrap.total_rows(7), 7);
    }

    /// 分两批到达的编辑也要继续合并，不能互相覆盖。
    #[test]
    fn note_edits_accumulates_across_batches() {
        let mut wrap = layout(&[1, 1, 1, 1]);
        wrap.note_edits([(2usize, 2usize, 1isize)].into_iter());
        wrap.note_edits([(0usize, 0usize, 0isize)].into_iter());
        let span = wrap.take_pending_edit().expect("待处理区间");
        assert_eq!((span.first, span.last, span.line_delta), (0, 2, 1));
    }

    /// 关闭软换行时不记录待处理区间（行高表恒等映射，无需测量）。
    #[test]
    fn note_edits_ignored_when_disabled() {
        let mut wrap = WrapLayout::default();
        wrap.rebuild(false, 240.0, Vec::new(), &[]);
        wrap.note_edits([(0usize, 3usize, 2isize)].into_iter());
        assert!(!wrap.has_pending_edit());
        assert!(!wrap.is_full_stale());
    }
}
