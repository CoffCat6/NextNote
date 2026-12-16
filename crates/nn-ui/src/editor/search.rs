//! 查找 / 替换：状态与动作（逻辑委托 nn-engine::search）。
//!
//! 匹配高亮由 `element` 读取 `matches` 绘制；本模块只管状态机：
//! * `open` 时以当前选区（非空）预填查询
//! * 查询变化 → 重算匹配 → 定位到光标处或之后的第一个匹配
//! * Enter / Shift+Enter 在匹配间循环；Esc 关闭并把光标留在当前匹配
//! * 替换走 nn-engine 的事务（可撤销）；全部替换后匹配重算

use std::ops::Range;

use gpui::{Context, Window};
use nn_engine::{SearchOptions, search};

use super::{
    CodeEditor, EditorEvent, Find, FindNext, FindPrev, Replace, ReplaceAll, ToggleFindCase,
    ToggleFindRegex, ToggleFindWholeWord,
};

/// 查找面板状态。
#[derive(Debug, Default, Clone, PartialEq)]
pub struct SearchState {
    pub open: bool,
    pub query: String,
    pub replacement: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub use_regex: bool,
    /// 替换时保留原文大小写（engine 已有 `apply_preserve_case`）。
    pub preserve_case: bool,
    /// 当前匹配序号（0 起），用于 "n / total" 显示。
    pub current: usize,
    /// 全部匹配（全局字节偏移）。
    pub matches: Vec<Range<usize>>,
    /// 查询是非法正则（只在 use_regex 下可能）。
    pub invalid: bool,
    /// 是否只在实际选区范围内查找 / 替换（打开面板时的选区快照）。
    pub in_selection: bool,
    /// 打开查找面板时的选区快照；之后选中匹配不会改变作用域。
    pub selection_scope: Option<Range<usize>>,
}

impl SearchState {
    fn options(&self) -> SearchOptions {
        SearchOptions {
            case_sensitive: self.case_sensitive,
            whole_word: self.whole_word,
            use_regex: self.use_regex,
            preserve_case: self.preserve_case,
            scope: self.selection_scope.clone().filter(|_| self.in_selection),
        }
    }
}

impl CodeEditor {
    // ---- 打开 / 关闭 ----

    pub(super) fn on_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        self.open_search(cx);
        window.focus(&self.search_query_focus(cx));
    }

    pub(super) fn on_find_next(&mut self, _: &FindNext, _: &mut Window, cx: &mut Context<Self>) {
        if self.search.open {
            self.search_next(cx);
        }
    }

    pub(super) fn on_find_prev(&mut self, _: &FindPrev, _: &mut Window, cx: &mut Context<Self>) {
        if self.search.open {
            self.search_prev(cx);
        }
    }

    /// 打开查找面板：非空选区作为初始查询与“选区内查找”的作用域快照。
    pub fn open_search(&mut self, cx: &mut Context<Self>) {
        if !self.search.open {
            let selected_range = (!self.sel.is_empty()).then(|| self.sel.range());
            self.search.selection_scope = selected_range.clone();
            self.search.in_selection = false;
            if let Some(range) = selected_range {
                let selected = self.doc.text_slice(range);
                if !selected.is_empty() && !selected.contains('\n') {
                    self.search.query = selected;
                }
            }
        }
        self.search.open = true;
        self.recompute_matches(cx);
        cx.notify();
    }

    pub fn close_search(&mut self, cx: &mut Context<Self>) {
        self.search.open = false;
        self.search.matches.clear();
        self.search.current = 0;
        // 关闭面板时取消挂起的防抖重算，避免关闭后光标又被拽到匹配处。
        self.search_debounce = None;
        cx.notify();
    }

    /// 切换“仅在选区内查找”。作用域取打开面板时的选区快照，
    /// 后续选中匹配不会把作用域缩成一个匹配。
    pub fn toggle_search_in_selection(&mut self, cx: &mut Context<Self>) {
        if self.search.in_selection {
            self.search.in_selection = false;
        } else if self.search.selection_scope.is_some() {
            self.search.in_selection = true;
        } else {
            self.status_message = Some("先在编辑器中选中一段文本，再打开查找即可限定选区".into());
            cx.notify();
            return;
        }
        self.recompute_matches(cx);
    }

    // ---- 选项切换 ----

    pub(super) fn on_toggle_case(
        &mut self,
        _: &ToggleFindCase,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search.case_sensitive = !self.search.case_sensitive;
        self.recompute_matches(cx);
    }

    pub(super) fn on_toggle_regex(
        &mut self,
        _: &ToggleFindRegex,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search.use_regex = !self.search.use_regex;
        self.recompute_matches(cx);
    }

    pub(super) fn on_toggle_whole_word(
        &mut self,
        _: &ToggleFindWholeWord,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search.whole_word = !self.search.whole_word;
        self.recompute_matches(cx);
    }

    // ---- 查询更新 ----

    /// 查询文本变化（由搜索输入框回调）。同步重算，供测试与一次性调用。
    pub fn set_search_query(&mut self, query: &str, cx: &mut Context<Self>) {
        self.search.query = query.to_string();
        self.recompute_matches(cx);
    }

    /// 查询输入防抖：立即更新查询文本，但把匹配重算推迟到短暂空闲后。
    ///
    /// 逐键全量扫描大文档在大小写不敏感 / 正则分支需复制全文并重扫，代价明显；
    /// 防抖把连续输入合并成一次重算，输入过程不再逐键卡顿。
    pub(super) fn schedule_search_recompute(&mut self, query: String, cx: &mut Context<Self>) {
        self.search.query = query;
        cx.notify();
        let delay = std::time::Duration::from_millis(100);
        // 直接替换任务句柄：旧任务 Drop 即被取消，实现“重新计时”。
        self.search_debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |editor, cx| {
                editor.search_debounce = None;
                // 若期间面板已关闭，则不再重算（避免关闭后光标被拽到匹配处）。
                if editor.search.open {
                    editor.recompute_matches(cx);
                }
            })
            .ok();
        }));
    }

    /// 立即结算尚未执行的防抖重算（提交 / 导航 / 替换前调用）。
    ///
    /// 只刷新 `matches`/`current`，**不移动选区**，因此导航与替换仍从用户当前光标出发，
    /// 不会被打断或跳到意外的匹配。
    pub(super) fn flush_search_recompute(&mut self, cx: &mut Context<Self>) {
        if self.search_debounce.take().is_some() {
            self.refresh_matches(cx);
            cx.notify();
        }
    }

    pub fn set_search_replacement(&mut self, replacement: &str, cx: &mut Context<Self>) {
        self.search.replacement = replacement.to_string();
        cx.notify();
    }

    /// 按当前查询重算 `matches` 并更新高亮用的 `current`，但**不移动选区**。
    fn refresh_matches(&mut self, _cx: &mut Context<Self>) {
        let query = self.search.query.clone();
        if query.is_empty() {
            self.search.matches.clear();
            self.search.current = 0;
            self.search.invalid = false;
            return;
        }
        if self.search.use_regex && !search::is_valid_regex(&query) {
            self.search.matches.clear();
            self.search.current = 0;
            self.search.invalid = true;
            return;
        }
        self.search.invalid = false;
        self.search.matches =
            search::find_all_with_search(&self.doc, &query, self.search.options());
        // current 取光标处/之后的第一个匹配（用于高亮“当前匹配”）。
        let head = self.sel.head;
        self.search.current = self
            .search
            .matches
            .iter()
            .position(|m| m.start >= head)
            .unwrap_or(0);
    }

    /// 重算匹配并把"当前匹配"定位/选中到光标处或之后的第一个（输入 / 选项变化时）。
    pub(super) fn recompute_matches(&mut self, cx: &mut Context<Self>) {
        self.refresh_matches(cx);
        if !self.search.matches.is_empty() {
            self.select_match(self.search.current, cx);
        }
        cx.notify();
    }

    // ---- 导航 ----

    fn select_match(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(range) = self.search.matches.get(index).cloned() else {
            return;
        };
        self.search.current = index;
        self.sel = nn_engine::Selection {
            anchor: range.start,
            head: range.end,
        };
        self.unfold_cursor_if_hidden();
        self.ensure_cursor_visible();
        cx.notify();
    }

    pub(super) fn search_next(&mut self, cx: &mut Context<Self>) {
        self.flush_search_recompute(cx);
        let total = self.search.matches.len();
        if total == 0 {
            return;
        }
        // 光标在某个匹配末尾（即选中了它）时前进到下一个；否则定位到光标处/之后的第一个
        let head = self.sel.head;
        let next = self.search.matches.iter().position(|m| m.start >= head);
        // 循环到开头
        let index = next.unwrap_or(0);
        self.select_match(index, cx);
    }

    pub(super) fn search_prev(&mut self, cx: &mut Context<Self>) {
        self.flush_search_recompute(cx);
        let total = self.search.matches.len();
        if total == 0 {
            return;
        }
        let anchor = self.sel.anchor.min(self.sel.head);
        let prev = self.search.matches.iter().rposition(|m| m.start < anchor);
        // 循环到末尾
        let index = prev.unwrap_or(total - 1);
        self.select_match(index, cx);
    }

    // ---- 替换 ----

    pub(super) fn on_replace(&mut self, _: &Replace, _: &mut Window, cx: &mut Context<Self>) {
        self.replace_current(cx);
    }

    pub(super) fn on_replace_all(
        &mut self,
        _: &ReplaceAll,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace_all(cx);
    }

    /// 替换当前匹配（光标不在匹配上时先跳到下一个匹配，不替换——与主流编辑器一致）。
    pub fn replace_current(&mut self, cx: &mut Context<Self>) -> bool {
        self.flush_search_recompute(cx);
        if self.search.matches.is_empty() {
            return false;
        }
        // 选区必须恰好是某个匹配（select_match 设置的 anchor/head）
        let (anchor, head) = (self.sel.anchor, self.sel.head);
        let on_match =
            self.search.matches.iter().any(|m| {
                (m.start == anchor && m.end == head) || (m.start == head && m.end == anchor)
            });
        if !on_match {
            self.search_next(cx);
            return false;
        }
        let query = self.search.query.clone();
        let replacement = self.search.replacement.clone();
        let opts = self.search.options();
        let now = self.now();
        let replaced = self.edit_count(cx, |doc, sel, history| {
            usize::from(search::replace_current_with_search(
                doc,
                sel,
                history,
                &query,
                &replacement,
                opts,
                now,
            ))
        }) == 1;
        // 替换后文本变化，重算并停在原位置的下一个匹配
        self.recompute_matches(cx);
        if replaced && !self.search.matches.is_empty() {
            self.select_match(self.search.current, cx);
        }
        replaced
    }

    pub fn replace_all(&mut self, cx: &mut Context<Self>) -> usize {
        self.flush_search_recompute(cx);
        if self.search.query.is_empty() || self.search.matches.is_empty() {
            return 0;
        }
        let query = self.search.query.clone();
        let replacement = self.search.replacement.clone();
        let opts = self.search.options();
        let now = self.now();
        let count = self.edit_count(cx, |doc, sel, history| {
            search::replace_all_with_search(doc, sel, history, &query, &replacement, opts, now)
        });
        self.recompute_matches(cx);
        count
    }

    /// `edit` 的带返回值变体。
    fn edit_count(
        &mut self,
        cx: &mut Context<Self>,
        run: impl FnOnce(
            &mut nn_core::TextDocument,
            &mut nn_engine::Selection,
            &mut nn_engine::History,
        ) -> usize,
    ) -> usize {
        let count = run(&mut self.doc, &mut self.sel, &mut self.history);
        self.dirty = true;
        self.invalidate_from_edit_log();
        cx.emit(EditorEvent::Changed);
        self.after_move(cx);
        count
    }
}
