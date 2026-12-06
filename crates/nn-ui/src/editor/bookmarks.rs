//! 行级书签动作：Ctrl+F2 切换 / F2 下一个 / Shift+F2 上一个。
//!
//! 书签数据在 `nn_engine::Bookmarks`（纯逻辑）；这里只做「光标行 → 切换 / 跳转」。

use gpui::{Context, Window};

use super::{CodeEditor, NextBookmark, PrevBookmark, ToggleBookmark};

impl CodeEditor {
    /// 切换光标所在逻辑行的书签。
    pub fn toggle_bookmark_at_cursor(&mut self, cx: &mut Context<Self>) -> bool {
        let line = self.cursor_line();
        let added = self.bookmarks.toggle(line);
        self.set_status(
            if added {
                "已添加书签"
            } else {
                "已移除书签"
            },
            cx,
        );
        cx.notify();
        added
    }

    /// 跳到下一个书签（末尾回绕）。
    pub fn goto_next_bookmark(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(line) = self.bookmarks.next_from(self.cursor_line()) else {
            return false;
        };
        self.restore_cursor(line, 0, cx);
        self.ensure_cursor_visible();
        cx.notify();
        true
    }

    /// 跳到上一个书签（开头回绕）。
    pub fn goto_prev_bookmark(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(line) = self.bookmarks.prev_from(self.cursor_line()) else {
            return false;
        };
        self.restore_cursor(line, 0, cx);
        self.ensure_cursor_visible();
        cx.notify();
        true
    }

    /// 当前书签行（会话持久化 / 渲染读取）。
    pub fn bookmark_lines(&self) -> &[usize] {
        self.bookmarks.lines()
    }

    /// 载入书签（会话恢复）。
    pub fn set_bookmark_lines(&mut self, lines: Vec<usize>, cx: &mut Context<Self>) {
        let line_count = self.doc.line_count();
        self.bookmarks.set_lines(lines);
        self.bookmarks.retain_below(line_count);
        cx.notify();
    }

    pub(super) fn on_toggle_bookmark(
        &mut self,
        _: &ToggleBookmark,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_bookmark_at_cursor(cx);
    }

    pub(super) fn on_next_bookmark(
        &mut self,
        _: &NextBookmark,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.goto_next_bookmark(cx);
    }

    pub(super) fn on_prev_bookmark(
        &mut self,
        _: &PrevBookmark,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.goto_prev_bookmark(cx);
    }
}
