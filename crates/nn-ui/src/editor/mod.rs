//! 行式代码编辑器（M0 方案 B 的产品化形态，自 nn-app 的 spike 升级而来）。
//!
//! 职责边界：
//! * **文本与编辑语义全部委托 nn-engine**（光标移动 / 撞销重做 / 命令），
//!   本模块只持有状态、对接 GPUI 事件与 IME 协议——不重复实现任何编辑逻辑。
//! * 渲染在 [`element`]（虚拟化多行绘制），高亮在 [`highlight`]（syntect 增量缓存）。
//!
//! 坐标约定（继承 nextmd）：全文全局字节偏移为唯一坐标；IME 协议用 UTF-16，
//! 边界处转换。列按字符数计（可视列在渲染层处理 Tab）。
//!
//! 可测性：实体不依赖文件 IO；打开 / 保存由 app 层编排。键盘链路用
//! `#[gpui::test]` 驱动真实的 `dispatch_keystroke → handle_input → IME 协议`
//! 路径（见 `tests` 模块），可在 headless CI 跑。

mod element;
mod highlight;
mod ime;
mod search;
mod search_bar;
pub use search::SearchState;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::ops::Range;
use std::path::PathBuf;
use std::time::Instant;

use gpui::{
    App, ClipboardItem, Context, CursorStyle, EventEmitter, FocusHandle, Focusable, KeyBinding,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, ScrollDelta,
    ScrollWheelEvent, ShapedLine, Window, actions, div, prelude::*, px, rgb,
};
use nn_core::{EncodingId, Language, LineEnding, TextDocument};
use nn_engine::commands::SmartPairs;
use nn_engine::{History, Selection, commands};

use crate::scrollbar::{ScrollState, ScrollbarState};
use crate::theme::Theme;

actions!(
    editor,
    [
        Backspace,
        Delete,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        Home,
        End,
        SelectHome,
        SelectEnd,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        SelectAll,
        Enter,
        TabKey,
        ShiftTab,
        Paste,
        Cut,
        Copy,
        Save,
        Undo,
        Redo,
        MoveLinesUp,
        MoveLinesDown,
        DuplicateLines,
        Find,
        FindNext,
        FindPrev,
        Replace,
        ReplaceAll,
        Escape,
        ToggleFindCase,
        ToggleFindRegex,
        ToggleFindWholeWord,
    ]
);

/// 文档来源与持久化元信息（打开时由 app 层注入，保存时原样带回）。
#[derive(Debug, Clone)]
pub struct DocumentMeta {
    pub path: Option<PathBuf>,
    pub encoding: EncodingId,
    pub eol: LineEnding,
    pub language: &'static Language,
}

/// 编辑器外观与缩进偏好（对应 app 层 Settings 的编辑器部分）。
#[derive(Debug, Clone, PartialEq)]
pub struct EditorPrefs {
    pub font_family: String,
    pub font_size: f32,
    pub line_height: f32,
    /// Tab 宽度（空格数，1–8）。
    pub tab_width: usize,
    /// Tab 键插入空格（false = 插入制表符）。
    pub insert_spaces: bool,
}

impl Default for EditorPrefs {
    fn default() -> Self {
        Self {
            font_family: "Maple Mono NF CN".to_string(),
            font_size: 14.0,
            line_height: 21.0,
            tab_width: 4,
            insert_spaces: true,
        }
    }
}

/// 每帧可见行的布局（IME 候选框定位 / 鼠标命中测试）。
pub(crate) struct LineLayout {
    pub line: usize,
    /// 行内容左上角的窗口绝对坐标（已含 gutter 偏移与滚动位移）。
    pub origin: Point<Pixels>,
    pub shaped: ShapedLine,
}

/// 菜单 / 命令入口可调用的编辑命令（与快捷键共用同一套动作实现）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorCommand {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Find,
    Replace,
    FindNext,
    FindPrev,
}

/// 编辑器事件（UI 不落盘：保存 / 脏标记变化推给 app 层）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorEvent {
    /// 文本发生变化（app 层据此标记脏 + 安排自动保存）。
    Changed,
    /// 用户按下保存快捷键（app 层执行写盘）。
    Save,
}

/// 行式编辑器实体。
pub struct CodeEditor {
    pub(crate) focus_handle: FocusHandle,
    pub(crate) doc: TextDocument,
    pub(crate) meta: DocumentMeta,
    pub(crate) sel: Selection,
    /// 期望列：垂直移动时保持（短行下移再上回不丢列）。
    pub(crate) desired_col: Cell<usize>,
    pub(crate) history: History,
    pub(crate) marked_range: Option<Range<usize>>,
    pub(crate) theme: Theme,
    pub(crate) line_height: f32,
    pub(crate) font_size: f32,
    pub(crate) mono_font: String,
    /// 滚动位置与上限（滚动条 / 滚轮 / 光标跟随共用）。
    pub(crate) scroll: ScrollState,
    /// 滚动条拖拽状态（跨帧）。
    pub(crate) scrollbar: ScrollbarState,
    pub(crate) is_dragging: Cell<bool>,
    pub(crate) dirty: bool,
    pub(crate) status_message: Option<String>,
    pub(crate) hl: highlight::LineHighlighter,
    /// 渲染层回写（paint 期间更新；IME / 命中测试读取）。
    pub(crate) layout: std::cell::RefCell<Option<std::rc::Rc<Vec<LineLayout>>>>,
    pub(crate) element_bounds: Cell<Option<gpui::Bounds<Pixels>>>,
    pub(crate) gutter_width: Cell<f32>,
    pub(crate) pairs: SmartPairs,
    pub(crate) prefs: EditorPrefs,
    /// 是否绘制行号列。
    pub(crate) show_line_numbers: bool,
    /// 查找 / 替换面板状态。
    pub(crate) search: search::SearchState,
    /// 查找 / 替换两个输入框（打开面板时创建）。
    pub(crate) search_inputs: Option<search_bar::SearchInputs>,
}

impl EventEmitter<EditorEvent> for CodeEditor {}

impl CodeEditor {
    pub fn new(
        doc: TextDocument,
        meta: DocumentMeta,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let pairs = SmartPairs::code();
        Self {
            focus_handle: cx.focus_handle(),
            hl: highlight::LineHighlighter::new(meta.language, theme.is_dark()),
            doc,
            meta,
            sel: Selection::collapsed(0),
            desired_col: Cell::new(0),
            history: History::new(),
            marked_range: None,
            theme,
            line_height: 21.0,
            font_size: 14.0,
            mono_font: "Maple Mono NF CN".to_string(),
            scroll: ScrollState::default(),
            scrollbar: ScrollbarState::new(),
            is_dragging: Cell::new(false),
            dirty: false,
            status_message: None,
            layout: std::cell::RefCell::new(None),
            element_bounds: Cell::new(None),
            gutter_width: Cell::new(44.0),
            pairs,
            prefs: EditorPrefs::default(),
            show_line_numbers: true,
            search: search::SearchState::default(),
            search_inputs: None,
        }
    }

    /// 执行菜单 / 命令面板命令；窗口参数用于查找面板等需要转移焦点的动作。
    pub fn run_command(
        &mut self,
        command: EditorCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            EditorCommand::Undo => self.on_undo(&Undo, window, cx),
            EditorCommand::Redo => self.on_redo(&Redo, window, cx),
            EditorCommand::Cut => self.on_cut(&Cut, window, cx),
            EditorCommand::Copy => self.on_copy(&Copy, window, cx),
            EditorCommand::Paste => self.on_paste(&Paste, window, cx),
            EditorCommand::SelectAll => self.on_select_all(&SelectAll, window, cx),
            EditorCommand::Find => self.on_find(&Find, window, cx),
            EditorCommand::Replace => self.on_replace(&Replace, window, cx),
            EditorCommand::FindNext => self.on_find_next(&FindNext, window, cx),
            EditorCommand::FindPrev => self.on_find_prev(&FindPrev, window, cx),
        }
    }

    pub fn focus(&self, window: &mut Window) {
        window.focus(&self.focus_handle.clone());
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        if self.theme != theme {
            let dark_changed = self.theme.is_dark() != theme.is_dark();
            self.theme = theme;
            if dark_changed {
                self.hl.set_dark(theme.is_dark());
            }
            cx.notify();
        }
    }

    pub fn set_status(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.status_message = Some(message.into());
        cx.notify();
    }

    /// 应用外观偏好（设置窗口 / 启动时从 Settings 注入）。
    pub fn set_prefs(&mut self, prefs: EditorPrefs, cx: &mut Context<Self>) {
        if self.prefs != prefs {
            self.prefs = prefs.clone();
            self.mono_font = prefs.font_family;
            self.font_size = prefs.font_size.clamp(8.0, 48.0);
            self.line_height = (prefs.font_size.clamp(8.0, 48.0)
                * (prefs.line_height / prefs.font_size.max(1.0)))
            .max(prefs.font_size + 2.0);
            cx.notify();
        }
    }

    pub fn prefs(&self) -> &EditorPrefs {
        &self.prefs
    }

    pub fn set_show_line_numbers(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.show_line_numbers != show {
            self.show_line_numbers = show;
            cx.notify();
        }
    }

    /// 文本（内存模型恒为 LF）。
    pub fn text(&self) -> String {
        self.doc.text()
    }

    /// 序列化为写盘字节（按文件原有编码 + 换行还原）。
    pub fn bytes_for_save(&self) -> Vec<u8> {
        let text = nn_core::apply_line_ending(&self.doc.text(), self.eol());
        nn_core::encode(
            &text,
            self.meta.encoding,
            self.meta.encoding == EncodingId::Utf8Bom,
        )
    }

    pub fn meta(&self) -> &DocumentMeta {
        &self.meta
    }

    pub fn meta_mut(&mut self) -> &mut DocumentMeta {
        &mut self.meta
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn clear_dirty(&mut self) {
        self.dirty = false;
    }

    /// 重载为新内容（外部修改 / 以编码重载 / 撤销保存）。
    pub fn reload(&mut self, doc: TextDocument, meta: DocumentMeta, cx: &mut Context<Self>) {
        self.doc = doc;
        self.meta = meta;
        self.sel = Selection::collapsed(0);
        self.desired_col.set(0);
        self.history = History::new();
        self.marked_range = None;
        self.dirty = false;
        self.hl.reset();
        cx.notify();
    }

    /// 关联文件路径（另存为 / 首次保存）。
    ///
    /// 语言判定随扩展名更新；只有语言真的变化时才重建高亮缓存（保留已解析状态）。
    /// 编码 / 换行保持文档当前值（调用方如需改由 `meta_mut` 处理）。
    pub fn set_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut end = self.doc.len_bytes().min(4096);
        while end > 0 && !self.doc.is_char_boundary(end) {
            end -= 1;
        }
        let head = self.doc.text_slice(0..end);
        let language = nn_core::detect_language(&file_name, &head);
        if language.id != self.meta.language.id {
            self.meta.language = language;
            self.hl = highlight::LineHighlighter::new(language, self.theme.is_dark());
        }
        self.meta.path = Some(path);
        cx.notify();
    }

    /// 从恢复快照载入正文：替换文档、清空历史与滚动，标记为脏。
    ///
    /// **不**发 `EditorEvent::Changed`：恢复出来的内容不应该在用户还没确认时
    /// 就被自动保存写回磁盘。用户下一次编辑会照常触发自动保存。
    pub fn restore_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.doc = TextDocument::new(text);
        self.sel = Selection::collapsed(0);
        self.desired_col.set(0);
        self.history = History::new();
        self.marked_range = None;
        self.dirty = true;
        self.hl.reset();
        self.scroll.set_offset(0.0);
        self.scroll.set_max(0.0);
        cx.notify();
    }

    /// 标记为脏（恢复快照 / 外部重载用；不发事件）。
    pub fn mark_dirty(&mut self, cx: &mut Context<Self>) {
        if !self.dirty {
            self.dirty = true;
            cx.notify();
        }
    }

    pub fn encoding(&self) -> EncodingId {
        self.meta.encoding
    }

    pub fn eol(&self) -> LineEnding {
        self.meta.eol
    }

    /// 外部（面板 / 命令）修改文本后调用：全量失效派生缓存。
    pub fn replace_all_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let doc = TextDocument::new(text);
        self.reload(doc, self.meta.clone(), cx);
        self.dirty = true;
        cx.emit(EditorEvent::Changed);
    }

    fn now(&self) -> Instant {
        Instant::now()
    }

    // ---- 编辑出口：所有改变文本的路径统一在此收口 ----

    /// 由 EditLog 推导需要失效的起始行（撤销 / 批量替换等多点编辑也正确）。
    fn invalidate_from_edit_log(&mut self) {
        let log = self.doc.take_edit_log();
        if log.overflow {
            self.hl.reset();
            return;
        }
        let Some(first) = log.records.first() else {
            return;
        };
        let start_line = log
            .records
            .iter()
            .map(|record| record.first_line)
            .min()
            .unwrap_or(first.first_line);
        self.hl.invalidate_from(start_line);
    }

    // ---- 光标 / 选区 ----

    /// 查找面板诊断信息（真实窗口自测用）：(是否打开, 匹配数, 当前选区)。
    pub fn search_state(&self) -> (bool, usize, Range<usize>) {
        (
            self.search.open,
            self.search.matches.len(),
            self.sel.range(),
        )
    }

    /// 诊断信息（真实窗口自测用）：(文档行数, 高亮缓存行数, 光标偏移)。
    pub fn selftest_state(&self) -> (usize, usize, usize) {
        (self.doc.line_count(), self.hl.cached_lines(), self.sel.head)
    }

    pub fn cursor_offset(&self) -> usize {
        self.sel.head
    }

    pub fn selection(&self) -> Range<usize> {
        self.sel.range()
    }

    /// 顶部可见行号（会话恢复用，0 起）。
    pub fn scroll_line(&self) -> usize {
        (self.scroll.offset() / self.line_height).floor().max(0.0) as usize
    }

    /// 恢复光标到 (行, 列)（**0 起**，与 `SessionState` 一致；测试 / 会话恢复用）。
    /// 越界时钳到文档范围。
    pub fn restore_cursor(&mut self, line: usize, col: usize, cx: &mut Context<Self>) {
        let line = line.min(self.doc.line_count().saturating_sub(1));
        let offset = self.doc.offset_at_col(line, col);
        self.sel = Selection::collapsed(offset);
        self.sync_desired_col();
        self.ensure_cursor_visible();
        cx.notify();
    }

    /// 恢复首个可见行（0 起）；视口尺寸未知时只按内容高度钳制，
    /// 渲染层 prepaint 会再按当前视口夹一次。
    pub fn set_scroll_line(&mut self, line: usize, cx: &mut Context<Self>) {
        let last = self.doc.line_count().saturating_sub(1);
        let line = line.min(last);
        self.scroll.set_offset(line as f32 * self.line_height);
        cx.notify();
    }

    /// 诊断：IME 相关状态 (文本, 光标, 文档长度, 组词范围)。
    pub fn ime_state(&self) -> (String, usize, usize, Option<Range<usize>>) {
        (
            self.doc.text(),
            self.sel.head,
            self.doc.len_bytes(),
            self.marked_range.clone(),
        )
    }

    /// 测试辅助：文档字节长度。
    pub fn doc_len(&self) -> usize {
        self.doc.len_bytes()
    }

    /// 测试辅助：是否无组词范围。
    pub fn marked_range_is_none(&self) -> bool {
        self.marked_range.is_none()
    }

    /// 测试辅助：直接放置光标。
    pub fn set_cursor_for_test(&mut self, offset: usize, cx: &mut Context<Self>) {
        let offset = offset.min(self.doc.len_bytes());
        self.sel = Selection::collapsed(offset);
        self.sync_desired_col();
        cx.notify();
    }

    /// 状态栏：1 起的 (行, 列)。
    pub fn line_col(&self) -> (usize, usize) {
        let head = self.sel.head.min(self.doc.len_bytes());
        (self.doc.line_of(head) + 1, self.doc.col_of(head) + 1)
    }

    /// 同步期望列（水平移动 / 鼠标定位后调用）。
    fn sync_desired_col(&self) {
        self.desired_col.set(self.doc.col_of(self.sel.head));
    }

    // ---- 滚动 ----

    fn content_height(&self) -> f32 {
        self.doc.line_count() as f32 * self.line_height
    }

    /// 让光标行保持可见。
    pub fn ensure_cursor_visible(&self) {
        let Some(bounds) = self.element_bounds.get() else {
            return;
        };
        let head = self.sel.head.min(self.doc.len_bytes());
        let line = self.doc.line_of(head);
        let (line_top, line_bottom) = (
            line as f32 * self.line_height,
            (line + 1) as f32 * self.line_height,
        );
        let view_h = f32::from(bounds.size.height);
        let mut scroll = self.scroll.offset();
        if line_top < scroll {
            scroll = line_top;
        } else if line_bottom > scroll + view_h {
            scroll = line_bottom - view_h;
        }
        let scroll = scroll.clamp(0.0, (self.content_height() - view_h).max(0.0));
        self.scroll.set_offset(scroll);
    }

    // ---- 鼠标 ----

    fn on_mouse_down(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.is_dragging.set(true);
        let offset = self.offset_at(event.position);
        if event.modifiers.shift {
            self.sel.head = offset;
            self.sync_desired_col();
            cx.notify();
        } else {
            self.sel = Selection::collapsed(offset);
            self.sync_desired_col();
            cx.notify();
        }
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_dragging.get() {
            self.sel.head = self.offset_at(event.position);
            cx.notify();
        }
        _ = event;
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_dragging.set(false);
    }

    fn on_scroll_wheel(
        &mut self,
        event: &ScrollWheelEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let delta = match event.delta {
            ScrollDelta::Lines(lines) => lines.y * self.line_height * 3.0,
            ScrollDelta::Pixels(pixels) => f32::from(pixels.y),
        };
        let viewport = self
            .element_bounds
            .get()
            .map_or(0.0, |b| f32::from(b.size.height));
        let max_scroll = (self.content_height() - viewport).max(0.0);
        let scroll = (self.scroll.offset() - delta).clamp(0.0, max_scroll);
        self.scroll.set_offset(scroll);
        cx.notify();
    }

    /// 窗口坐标 → 全局字节偏移（落在字素边界外时由引擎的光标函数规整）。
    fn offset_at(&self, position: Point<Pixels>) -> usize {
        let Some(bounds) = self.element_bounds.get() else {
            return 0;
        };
        let Some(layout) = self.layout.borrow().clone() else {
            return 0;
        };
        // y → 行号（先按行高估算，再用布局记录校正到可见范围）
        let local_y = f32::from(position.y - bounds.origin.y) + self.scroll.offset();
        let line =
            ((local_y / self.line_height).floor().max(0.0) as usize).min(self.doc.line_count() - 1);
        let Some(entry) = layout.iter().find(|entry| entry.line == line) else {
            return self.doc.line_start(line);
        };
        let x = position.x - entry.origin.x;
        let idx = entry.shaped.closest_index_for_x(x);
        self.doc.line_start(line) + idx.min(self.doc.line_end(line) - self.doc.line_start(line))
    }

    // ---- 视图 ----

    fn eol_label(&self) -> &'static str {
        match self.meta.eol {
            LineEnding::Lf => "LF",
            LineEnding::Crlf => "CRLF",
            LineEnding::Cr => "CR",
        }
    }
}

impl Focusable for CodeEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for CodeEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let status = self.status_message.clone();
        let (line, col) = self.line_col();
        let line_count = self.doc.line_count();
        let bytes = self.doc.len_bytes();
        let file_label = self
            .meta
            .path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "（未保存）".into());

        let search_bar = if self.search.open {
            self.ensure_search_inputs(cx);
            self.sync_query_into_input(cx);
            self.make_search_bar(cx)
                .map(gpui::IntoElement::into_any_element)
        } else {
            None
        };

        div()
            .id("code-editor")
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .key_context("CodeEditor")
            .track_focus(&self.focus_handle.clone())
            .cursor(CursorStyle::IBeam)
            .bg(rgb(theme.body_bg))
            .on_scroll_wheel(cx.listener(Self::on_scroll_wheel))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_action(cx.listener(Self::on_backspace))
            .on_action(cx.listener(Self::on_delete))
            .on_action(cx.listener(Self::on_left))
            .on_action(cx.listener(Self::on_right))
            .on_action(cx.listener(Self::on_up))
            .on_action(cx.listener(Self::on_down))
            .on_action(cx.listener(Self::on_select_left))
            .on_action(cx.listener(Self::on_select_right))
            .on_action(cx.listener(Self::on_select_up))
            .on_action(cx.listener(Self::on_select_down))
            .on_action(cx.listener(Self::on_home))
            .on_action(cx.listener(Self::on_end))
            .on_action(cx.listener(Self::on_select_home))
            .on_action(cx.listener(Self::on_select_end))
            .on_action(cx.listener(Self::on_word_left))
            .on_action(cx.listener(Self::on_word_right))
            .on_action(cx.listener(Self::on_select_word_left))
            .on_action(cx.listener(Self::on_select_word_right))
            .on_action(cx.listener(Self::on_select_all))
            .on_action(cx.listener(Self::on_enter))
            .on_action(cx.listener(Self::on_tab))
            .on_action(cx.listener(Self::on_shift_tab))
            .on_action(cx.listener(Self::on_paste))
            .on_action(cx.listener(Self::on_cut))
            .on_action(cx.listener(Self::on_copy))
            .on_action(cx.listener(Self::on_save))
            .on_action(cx.listener(Self::on_undo))
            .on_action(cx.listener(Self::on_redo))
            .on_action(cx.listener(Self::on_move_lines_up))
            .on_action(cx.listener(Self::on_move_lines_down))
            .on_action(cx.listener(Self::on_duplicate_lines))
            .on_action(cx.listener(Self::on_find))
            .on_action(cx.listener(Self::on_find_next))
            .on_action(cx.listener(Self::on_find_prev))
            .on_action(cx.listener(Self::on_replace))
            .on_action(cx.listener(Self::on_replace_all))
            .on_action(cx.listener(Self::on_escape))
            .on_action(cx.listener(Self::on_toggle_case))
            .on_action(cx.listener(Self::on_toggle_regex))
            .on_action(cx.listener(Self::on_toggle_whole_word))
            .text_size(px(self.font_size))
            .font_family(self.mono_font.clone())
            .line_height(px(self.line_height))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.))
                    .child(element::EditorElement {
                        editor: cx.entity(),
                    })
                    .child(crate::scrollbar::Scrollbar::vertical(
                        self.scroll.clone(),
                        self.scrollbar.clone(),
                        &theme,
                    )),
            )
            .children(search_bar)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_2()
                    .h(px(22.))
                    .text_size(px(11.))
                    .text_color(rgb(theme.muted))
                    .bg(rgb(theme.surface))
                    .child(file_label)
                    .child(self.meta.language.name.to_string())
                    .child(self.meta.encoding.label().to_string())
                    .child(self.eol_label().to_string())
                    .child(format!("行 {line}, 列 {col}"))
                    .child(format!("{line_count} 行 · {bytes} B"))
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_color(rgb(theme.blue))
                            .child(status.unwrap_or_else(|| {
                                if self.dirty {
                                    "已修改 · Ctrl+S 保存".into()
                                } else {
                                    "Ctrl+S 保存 · Ctrl+Z 撤销".into()
                                }
                            })),
                    ),
            )
    }
}

// ---------------------------------------------------------------------------
// 键盘动作（全部委托 nn-engine；本层只做收尾与滚动跟随）
// ---------------------------------------------------------------------------

impl CodeEditor {
    /// 光标移动收尾：同步期望列（水平移动）、光标行可见。
    fn after_move(&self, cx: &mut Context<Self>) {
        self.sync_desired_col();
        self.ensure_cursor_visible();
        cx.notify();
    }

    /// 垂直移动收尾：保留期望列。
    fn after_vertical_move(&self, cx: &mut Context<Self>) {
        self.ensure_cursor_visible();
        cx.notify();
    }

    /// 文本变更命令的统一执行器：跑引擎命令，再按 EditLog 失效高亮。
    fn edit(
        &mut self,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut TextDocument, &mut Selection, &mut History),
    ) {
        run(&mut self.doc, &mut self.sel, &mut self.history);
        self.dirty = true;
        self.invalidate_from_edit_log();
        cx.emit(EditorEvent::Changed);
        self.after_move(cx);
    }

    /// Esc：关闭查找面板并把焦点还给编辑区。
    fn on_escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.open {
            self.close_search(cx);
            window.focus(&self.focus_handle.clone());
        }
    }

    fn on_backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        let pairs = self.pairs.clone();
        self.edit(cx, |doc, sel, history| {
            commands::smart_backspace(doc, sel, history, &pairs, now);
        });
    }

    fn on_delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        self.edit(cx, |doc, sel, history| {
            commands::delete_forward(doc, sel, history, now);
        });
    }

    fn on_left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        commands::move_left(&self.doc, &mut self.sel, false);
        self.after_move(cx);
    }

    fn on_right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        commands::move_right(&self.doc, &mut self.sel, false);
        self.after_move(cx);
    }

    fn on_up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        let col = self.desired_col.get();
        commands::move_up(&self.doc, &mut self.sel, col, false);
        self.after_vertical_move(cx);
    }

    fn on_down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        let col = self.desired_col.get();
        commands::move_down(&self.doc, &mut self.sel, col, false);
        self.after_vertical_move(cx);
    }

    fn on_select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        commands::move_left(&self.doc, &mut self.sel, true);
        self.after_move(cx);
    }

    fn on_select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        commands::move_right(&self.doc, &mut self.sel, true);
        self.after_move(cx);
    }

    fn on_select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        let col = self.desired_col.get();
        commands::move_up(&self.doc, &mut self.sel, col, true);
        self.after_vertical_move(cx);
    }

    fn on_select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        let col = self.desired_col.get();
        commands::move_down(&self.doc, &mut self.sel, col, true);
        self.after_vertical_move(cx);
    }

    fn on_home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        commands::move_home(&self.doc, &mut self.sel, false);
        self.after_move(cx);
    }

    fn on_end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        commands::move_end(&self.doc, &mut self.sel, false);
        self.after_move(cx);
    }

    fn on_select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        commands::move_home(&self.doc, &mut self.sel, true);
        self.after_move(cx);
    }

    fn on_select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        commands::move_end(&self.doc, &mut self.sel, true);
        self.after_move(cx);
    }

    fn on_word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        commands::move_word_left(&self.doc, &mut self.sel, false);
        self.after_move(cx);
    }

    fn on_word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        commands::move_word_right(&self.doc, &mut self.sel, false);
        self.after_move(cx);
    }

    fn on_select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        commands::move_word_left(&self.doc, &mut self.sel, true);
        self.after_move(cx);
    }

    fn on_select_word_right(
        &mut self,
        _: &SelectWordRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        commands::move_word_right(&self.doc, &mut self.sel, true);
        self.after_move(cx);
    }

    fn on_select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        commands::select_all(&self.doc, &mut self.sel);
        cx.notify();
    }

    fn on_enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        self.edit(cx, |doc, sel, history| {
            commands::enter(doc, sel, history, now);
            commands::auto_indent(doc, sel, history, now);
        });
    }

    fn on_tab(&mut self, _: &TabKey, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        let width = self.prefs.tab_width;
        self.edit(cx, |doc, sel, history| {
            commands::indent_with(doc, sel, history, width, now);
        });
    }

    fn on_shift_tab(&mut self, _: &ShiftTab, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        let width = self.prefs.tab_width;
        self.edit(cx, |doc, sel, history| {
            commands::outdent_with(doc, sel, history, width, now);
        });
    }

    fn on_paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        let now = self.now();
        self.edit(cx, |doc, sel, history| {
            commands::paste(doc, sel, history, &text, now);
        });
    }

    fn on_cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if self.sel.is_empty() {
            return;
        }
        let text = commands::selection_text(&self.doc, &self.sel);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let now = self.now();
        self.edit(cx, |doc, sel, history| {
            let range = sel.range();
            commands::delete_range(doc, sel, history, range, now);
        });
    }

    fn on_copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.sel.is_empty() {
            let text = commands::selection_text(&self.doc, &self.sel);
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// 保存快捷键：UI 不落盘，推事件给 app 层。
    fn on_save(&mut self, _: &Save, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::Save);
    }

    fn on_undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        // 引擎返回撤销/重做后的光标锚点，必须回写选区——否则光标停在
        // 旧偏移上，后续按文档长度取值会越界
        if let Some(anchor) = self.history.undo(&mut self.doc) {
            self.sel = Selection::collapsed(anchor);
            self.marked_range = None;
            self.dirty = true;
            self.invalidate_from_edit_log();
            cx.emit(EditorEvent::Changed);
            self.after_move(cx);
        }
    }

    fn on_redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        // 引擎返回撤销/重做后的光标锚点，必须回写选区——否则光标停在
        // 旧偏移上，后续按文档长度取值会越界
        if let Some(anchor) = self.history.redo(&mut self.doc) {
            self.sel = Selection::collapsed(anchor);
            self.marked_range = None;
            self.dirty = true;
            self.invalidate_from_edit_log();
            cx.emit(EditorEvent::Changed);
            self.after_move(cx);
        }
    }

    fn on_move_lines_up(&mut self, _: &MoveLinesUp, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        self.edit(cx, |doc, sel, history| {
            commands::move_lines_up(doc, sel, history, now);
        });
    }

    fn on_move_lines_down(&mut self, _: &MoveLinesDown, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        self.edit(cx, |doc, sel, history| {
            commands::move_lines_down(doc, sel, history, now);
        });
    }

    fn on_duplicate_lines(&mut self, _: &DuplicateLines, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        self.edit(cx, |doc, sel, history| {
            commands::duplicate_lines(doc, sel, history, now);
        });
    }
}

// ---------------------------------------------------------------------------
// 键位表（编辑器级；app 层 `bind_keys` 直接取用，单点维护）
// ---------------------------------------------------------------------------

/// 编辑器键位：上下文 `CodeEditor`。`secondary-` 为 gpui 0.2.2 约定前缀。
pub fn keybindings() -> Vec<gpui::KeyBinding> {
    const C: Option<&str> = Some("CodeEditor");
    vec![
        KeyBinding::new("backspace", Backspace, C),
        KeyBinding::new("delete", Delete, C),
        KeyBinding::new("left", Left, C),
        KeyBinding::new("right", Right, C),
        KeyBinding::new("up", Up, C),
        KeyBinding::new("down", Down, C),
        KeyBinding::new("shift-left", SelectLeft, C),
        KeyBinding::new("shift-right", SelectRight, C),
        KeyBinding::new("shift-up", SelectUp, C),
        KeyBinding::new("shift-down", SelectDown, C),
        KeyBinding::new("home", Home, C),
        KeyBinding::new("end", End, C),
        KeyBinding::new("shift-home", SelectHome, C),
        KeyBinding::new("shift-end", SelectEnd, C),
        KeyBinding::new("secondary-left", WordLeft, C),
        KeyBinding::new("secondary-right", WordRight, C),
        KeyBinding::new("secondary-shift-left", SelectWordLeft, C),
        KeyBinding::new("secondary-shift-right", SelectWordRight, C),
        KeyBinding::new("secondary-a", SelectAll, C),
        KeyBinding::new("secondary-z", Undo, C),
        KeyBinding::new("secondary-y", Redo, C),
        KeyBinding::new("secondary-shift-z", Redo, C),
        KeyBinding::new("secondary-s", Save, C),
        KeyBinding::new("secondary-c", Copy, C),
        KeyBinding::new("secondary-x", Cut, C),
        KeyBinding::new("secondary-v", Paste, C),
        KeyBinding::new("enter", Enter, C),
        KeyBinding::new("tab", TabKey, C),
        KeyBinding::new("shift-tab", ShiftTab, C),
        KeyBinding::new("secondary-shift-up", MoveLinesUp, C),
        KeyBinding::new("secondary-shift-down", MoveLinesDown, C),
        KeyBinding::new("secondary-shift-d", DuplicateLines, C),
        KeyBinding::new("secondary-f", Find, C),
        KeyBinding::new("escape", Escape, C),
        // 查找导航（与菜单同名命令共用实现）
        KeyBinding::new("f3", FindNext, C),
        KeyBinding::new("shift-f3", FindPrev, C),
        // 面板打开时在输入框里按 Enter / Shift+Enter（上下文 TextInput）
        KeyBinding::new("enter", FindNext, Some("TextInput")),
        KeyBinding::new("shift-enter", FindPrev, Some("TextInput")),
    ]
}
