//! 行级书签：每个标签独立，按逻辑行（0 起）存储，保持升序去重。
//!
//! 纯逻辑、无 UI 依赖：编辑器渲染在 gutter 画标记，app 层负责会话持久化。

/// 一本书签集合（升序、去重）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bookmarks {
    lines: Vec<usize>,
}

impl Bookmarks {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn lines(&self) -> &[usize] {
        &self.lines
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn contains(&self, line: usize) -> bool {
        self.lines.binary_search(&line).is_ok()
    }

    /// 切换某行书签；返回 `true` 表示新加，`false` 表示移除。
    pub fn toggle(&mut self, line: usize) -> bool {
        match self.lines.binary_search(&line) {
            Ok(index) => {
                self.lines.remove(index);
                false
            }
            Err(index) => {
                self.lines.insert(index, line);
                true
            }
        }
    }

    /// 下一个书签行：严格大于 `line` 的第一个；没有则回绕到最小的。
    /// 空集合返回 `None`。
    pub fn next_from(&self, line: usize) -> Option<usize> {
        match self.lines.partition_point(|&b| b <= line) {
            index if index < self.lines.len() => Some(self.lines[index]),
            _ => self.lines.first().copied(),
        }
    }

    /// 上一个书签行：严格小于 `line` 的最后一个；没有则回绕到最大的。
    pub fn prev_from(&self, line: usize) -> Option<usize> {
        match self.lines.partition_point(|&b| b < line) {
            0 => self.lines.last().copied(),
            index => Some(self.lines[index - 1]),
        }
    }

    /// 批量恢复（会话载入）：排序去重后写入。
    pub fn set_lines(&mut self, mut lines: Vec<usize>) {
        lines.sort_unstable();
        lines.dedup();
        self.lines = lines;
    }

    pub fn clear(&mut self) {
        self.lines.clear();
    }

    /// 文档行数变化后裁剪越界行（删行编辑用）。
    pub fn retain_below(&mut self, line_count: usize) {
        self.lines.retain(|&line| line < line_count);
    }

    /// 在 `at` 行之前插入 `count` 行：其后的书签行号整体下移。
    pub fn shift_after(&mut self, at: usize, count: usize) {
        for line in &mut self.lines {
            if *line >= at {
                *line += count;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Bookmarks;

    #[test]
    fn toggle_adds_sorted_and_removes() {
        let mut b = Bookmarks::new();
        assert!(b.toggle(5));
        assert!(b.toggle(1));
        assert!(b.toggle(3));
        assert_eq!(b.lines(), &[1, 3, 5]);
        assert!(b.contains(3));
        assert!(!b.toggle(3));
        assert_eq!(b.lines(), &[1, 5]);
        assert!(!b.contains(3));
    }

    #[test]
    fn next_and_prev_wrap() {
        let mut b = Bookmarks::new();
        b.set_lines(vec![2, 4, 9]);
        // next：严格大于光标行，末尾回绕
        assert_eq!(b.next_from(0), Some(2));
        assert_eq!(b.next_from(2), Some(4));
        assert_eq!(b.next_from(9), Some(2));
        // prev：严格小于光标行，开头回绕
        assert_eq!(b.prev_from(9), Some(4));
        assert_eq!(b.prev_from(4), Some(2));
        assert_eq!(b.prev_from(2), Some(9));
        // 空集合
        assert_eq!(Bookmarks::new().next_from(3), None);
    }

    #[test]
    fn set_lines_sorts_dedups_and_retains() {
        let mut b = Bookmarks::new();
        b.set_lines(vec![5, 1, 5, 3]);
        assert_eq!(b.lines(), &[1, 3, 5]);
        b.retain_below(4);
        assert_eq!(b.lines(), &[1, 3]);
    }

    #[test]
    fn shift_after_moves_later_lines() {
        let mut b = Bookmarks::new();
        b.set_lines(vec![1, 5, 8]);
        b.shift_after(5, 2);
        assert_eq!(b.lines(), &[1, 7, 10]);
    }
}
