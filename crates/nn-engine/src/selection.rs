//! 选区（M1 W6-8：键盘命令状态机的核心状态）。
//!
//! 选区 = anchor（固定端）+ head（活动端），均为全局字节偏移。
//! 光标即 `head`；未选中时 anchor == head（塌缩）。
//! 移动命令由 [`crate::commands`] 按是否延伸（shift）更新本状态。

/// 选区状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    /// 塌缩到一个点（无选区）。
    pub fn collapsed(offset: usize) -> Self {
        Self {
            anchor: offset,
            head: offset,
        }
    }

    /// 规范化区间（start ≤ end）。
    pub fn range(&self) -> Range<usize> {
        if self.anchor <= self.head {
            self.anchor..self.head
        } else {
            self.head..self.anchor
        }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub fn is_collapsed(&self) -> bool {
        self.is_empty()
    }

    pub fn start(&self) -> usize {
        self.range().start
    }

    pub fn end(&self) -> usize {
        self.range().end
    }

    /// 选区是否为反向选择（head 在 anchor 之前）。
    pub fn is_reversed(&self) -> bool {
        self.head < self.anchor
    }
}

use std::ops::Range;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_normalization() {
        let sel = Selection { anchor: 9, head: 3 };
        assert_eq!(sel.range(), 3..9);
        assert!(sel.is_reversed());
        assert!(!sel.is_empty());

        let sel = Selection::collapsed(5);
        assert_eq!(sel.range(), 5..5);
        assert!(sel.is_empty());
        assert!(!sel.is_reversed());
    }
}
