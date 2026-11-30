//! 撤销栈与事务（计划书 4.3 / 难点 4）。
//!
//! 架构收益：事务只需记录 **文本逆操作**（Rope 插入/删除 + 被删文本），
//! 撤销时逆序应用逆操作即可精确还原文本，无需维护结构级的逆操作。
//!
//! 成组策略（计划书难点 4）：同类型命令 800ms 内连续发生合并为一个
//! 事务；类型切换或超时开启新事务。Input（打字/IME 提交）与
//! Delete（退格）成组，保证"一次 Ctrl+Z 撤掉一句话而不是一个字"。

use std::time::{Duration, Instant};

use nn_core::TextDocument;

/// 同类型命令的成组时间窗。
const GROUP_WINDOW: Duration = Duration::from_millis(800);
/// 撤销栈事务数量上限，避免长时间会话内存无界增长。
const MAX_UNDO_TXS: usize = 1000;
/// 撤销栈文本字节上限（64 MB）。
const MAX_UNDO_BYTES: usize = 64 * 1024 * 1024;

/// 命令类型（成组依据）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    /// 打字、IME 提交、Enter。
    Input,
    /// 退格、删除。
    Delete,
}

/// 单条文本编辑（前向）。删除记录被删文本，逆操作因此自包含。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RopeEdit {
    Insert {
        at: usize,
        text: String,
    },
    Delete {
        range: std::ops::Range<usize>,
        text: String,
    },
}

impl RopeEdit {
    fn inverse(&self) -> RopeEdit {
        match self {
            RopeEdit::Insert { at, text } => RopeEdit::Delete {
                range: *at..*at + text.len(),
                text: text.clone(),
            },
            RopeEdit::Delete { range, text } => RopeEdit::Insert {
                at: range.start,
                text: text.clone(),
            },
        }
    }

    /// 应用到文档，返回编辑后的光标锚点（插入末尾 / 删除起点）。
    fn apply(&self, doc: &mut TextDocument) -> usize {
        match self {
            RopeEdit::Insert { at, text } => doc.insert(*at, text),
            RopeEdit::Delete { range, text: _ } => {
                doc.delete(range.clone());
                range.start
            }
        }
    }
}

/// 事务：一批按前向顺序应用的文本编辑。
#[derive(Debug, Clone, Default)]
pub struct Transaction {
    edits: Vec<RopeEdit>,
}

impl Transaction {
    fn byte_size(&self) -> usize {
        self.edits
            .iter()
            .map(|e| match e {
                RopeEdit::Insert { text, .. } | RopeEdit::Delete { text, .. } => text.len(),
            })
            .sum()
    }
}

/// 撤销栈。
#[derive(Debug, Clone, Default)]
pub struct History {
    /// 撤销栈（同 crate 的 search 模块也需操作事务）。
    pub(crate) undo: Vec<Transaction>,
    redo: Vec<Transaction>,
    last_group: Option<(CommandKind, Instant)>,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    /// 记录一条编辑；符合成组条件时并入栈顶事务。
    pub fn record(&mut self, edit: RopeEdit, kind: CommandKind, now: Instant) {
        self.record_batch(vec![edit], kind, now);
    }

    /// 记录一批编辑（如 IME 提交 = 删 preedit + 插最终文本），整批并入
    /// 同一事务，保证撤销的原子性。
    pub fn record_batch(&mut self, edits: Vec<RopeEdit>, kind: CommandKind, now: Instant) {
        // 有重做分支时，新编辑使其失效（标准编辑器语义）
        self.redo.clear();
        let grouped = self.last_group.is_some_and(|(last_kind, at)| {
            last_kind == kind && now.duration_since(at) <= GROUP_WINDOW
        });
        match (grouped, self.undo.last_mut()) {
            (true, Some(tx)) => tx.edits.extend(edits),
            _ => self.undo.push(Transaction { edits }),
        }
        self.enforce_budget();
        self.last_group = Some((kind, now));
    }

    /// 超出事务数或字节预算时从栈底淘汰最旧事务（至少保留最新 1 条）。
    fn enforce_budget(&mut self) {
        if self.undo.len() > MAX_UNDO_TXS {
            let excess = self.undo.len() - MAX_UNDO_TXS;
            self.undo.drain(..excess);
        }
        let mut total: usize = self.undo.iter().map(Transaction::byte_size).sum();
        while total > MAX_UNDO_BYTES && self.undo.len() > 1 {
            let removed = self.undo.remove(0);
            total = total.saturating_sub(removed.byte_size());
        }
    }

    /// 撤销一个事务，返回新的光标锚点。
    pub fn undo(&mut self, doc: &mut TextDocument) -> Option<usize> {
        let tx = self.undo.pop()?;
        let mut anchor = None;
        for edit in tx.edits.iter().rev() {
            anchor = Some(edit.inverse().apply(doc));
        }
        self.redo.push(tx);
        self.last_group = None;
        anchor
    }

    /// 重做一个事务，返回新的光标锚点。
    pub fn redo(&mut self, doc: &mut TextDocument) -> Option<usize> {
        let tx = self.redo.pop()?;
        let mut anchor = None;
        for edit in &tx.edits {
            anchor = Some(edit.apply(doc));
        }
        self.undo.push(tx);
        anchor
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Selection;

    // 未来时刻序列：ms 单调递增即时间前进，且 duration_since 恒安全
    fn t(ms: u64) -> Instant {
        Instant::now() + Duration::from_millis(ms)
    }

    #[test]
    fn undo_redo_roundtrip_restores_text() {
        let mut doc = TextDocument::new("甲段");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(6);
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "乙段", t(100));
        assert_eq!(doc.text(), "甲段乙段");
        assert_eq!(hist.undo(&mut doc), Some(6));
        assert_eq!(doc.text(), "甲段");
        assert_eq!(hist.redo(&mut doc), Some(12));
        assert_eq!(doc.text(), "甲段乙段");
    }

    #[test]
    fn grouping_same_kind_within_window() {
        let mut doc = TextDocument::new("");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "你", t(0));
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "好", t(500));
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "吗", t(799));
        // 800ms 窗口内同类型 → 一个事务，一次撤销全撤
        assert_eq!(hist.undo(&mut doc), Some(0));
        assert_eq!(doc.text(), "");
        assert_eq!(hist.redo(&mut doc), Some(9));
        assert_eq!(doc.text(), "你好吗");
    }

    #[test]
    fn kind_switch_and_timeout_start_new_transaction() {
        let mut doc = TextDocument::new("ab");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(2);
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "x", t(0));
        crate::commands::backspace(&mut doc, &mut sel, &mut hist, t(100)); // 类型切换
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "y", t(200));
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "z", t(1200)); // 超时
        assert_eq!(doc.text(), "abyz");
        // 四个事务：[x 输入] [x 退格] [y 输入] [z 输入（超时）]
        hist.undo(&mut doc);
        assert_eq!(doc.text(), "aby");
        hist.undo(&mut doc);
        assert_eq!(doc.text(), "ab");
        hist.undo(&mut doc);
        assert_eq!(doc.text(), "abx");
        hist.undo(&mut doc);
        assert_eq!(doc.text(), "ab");
    }

    #[test]
    fn backspace_group_undoes_word() {
        let mut doc = TextDocument::new("中文ab");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(8); // "ab" 末尾（中=3 文=3 a=1 b=1）
        crate::commands::backspace(&mut doc, &mut sel, &mut hist, t(0));
        crate::commands::backspace(&mut doc, &mut sel, &mut hist, t(300));
        assert_eq!(doc.text(), "中文");
        assert_eq!(sel.head, 6);
        // 撤销把锚点回写给光标（UI 层同此约定）
        sel = Selection::collapsed(hist.undo(&mut doc).unwrap());
        assert_eq!(doc.text(), "中文ab");
        assert_eq!(sel.head, 8);
    }

    #[test]
    fn new_edit_clears_redo_branch() {
        let mut doc = TextDocument::new("");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "甲", t(0));
        sel = Selection::collapsed(hist.undo(&mut doc).unwrap()); // 撤销锚点回写光标
        assert!(hist.can_redo());
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "乙", t(100));
        assert!(!hist.can_redo());
        assert_eq!(doc.text(), "乙");
    }

    #[test]
    fn undo_across_multi_edit_restores_text() {
        let mut doc = TextDocument::new("一段");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(6);
        // Enter（Input）拆成两段 + 空行
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "\n\n", t(0));
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "二段", t(1000)); // 超窗 → 独立事务
        assert_eq!(doc.text(), "一段\n\n二段");
        hist.undo(&mut doc); // 撤"二段"
        assert_eq!(doc.text(), "一段\n\n");
        hist.undo(&mut doc); // 撤"\n\n"，文本精确还原
        assert_eq!(doc.text(), "一段");
    }

    #[test]
    fn undo_stack_respects_max_transaction_cap() {
        let mut doc = TextDocument::new("");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);
        let base = Instant::now();
        for i in 0..(MAX_UNDO_TXS + 50) {
            // 相邻编辑间隔超过 GROUP_WINDOW，产生独立事务
            let ts = base + Duration::from_millis((i as u64 + 1) * 1000);
            crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "a", ts);
        }
        assert_eq!(hist.undo.len(), MAX_UNDO_TXS);
    }
}
