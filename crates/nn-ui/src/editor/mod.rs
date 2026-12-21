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

mod bookmarks;
mod element;
mod fold;
mod highlight;
mod ime;
mod minimap;
mod search;
mod search_bar;
mod wrap;
pub(crate) use fold::FoldState;
pub use search::SearchState;
pub(crate) use wrap::WrapLayout;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::ops::Range;
use std::path::PathBuf;
use std::time::Instant;

use gpui::{
    App, ClipboardItem, Context, CursorStyle, EventEmitter, FocusHandle, Focusable, FontFallbacks,
    FontFeatures, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    Point, Render, ScrollDelta, ScrollWheelEvent, TextRun, Window, WindowTextSystem, WrappedLine,
    actions, div, prelude::*, px, rgb,
};
use nn_core::{EncodingId, Language, LineEnding, TextDocument};
use nn_engine::commands::SmartPairs;
use nn_engine::{History, SearchOptions, Selection, bracket_match, commands, cursor};

use crate::scrollbar::{ScrollState, ScrollbarState};
use crate::theme::Theme;

actions!(
    editor,
    [
        Backspace,
        Delete,
        DeleteWordBack,
        DeleteWordForward,
        DeleteLine,
        JumpToMatchingBracket,
        AcceptOurs,
        AcceptTheirs,
        Completion,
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
        ToggleComment,
        ToggleBlockComment,
        JoinLines,
        InsertLineBelow,
        InsertLineAbove,
        DeleteToLineEnd,
        DeleteToLineStart,
        TransposeChars,
        Find,
        FindNext,
        FindPrev,
        Replace,
        ReplaceAll,
        Escape,
        ToggleFindCase,
        ToggleFindRegex,
        ToggleFindWholeWord,
        FoldAtCursor,
        UnfoldAtCursor,
        FoldAll,
        UnfoldAll,
        AddCursorUp,
        AddCursorDown,
        PageUp,
        PageDown,
        SelectPageUp,
        SelectPageDown,
        DocumentStart,
        DocumentEnd,
        SelectDocumentStart,
        SelectDocumentEnd,
        SelectLine,
        SelectNextOccurrence,
        SelectAllOccurrences,
        TransformUpper,
        TransformLower,
        TransformTitle,
        TransformCamel,
        TransformPascal,
        TransformSnake,
        TransformKebab,
        TransformConstant,
        SortLines,
        SortLinesDesc,
        SortLinesIgnoreCase,
        SortLinesByLength,
        DedupeLines,
        ReverseLines,
        RemoveBlankLines,
        TrimTrailingWhitespace,
        TabsToSpaces,
        SpacesToTabs,
        ToggleBookmark,
        NextBookmark,
        PrevBookmark,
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
    /// 自动换行（软换行）。
    pub word_wrap: bool,
    /// 软换行悬挂缩进（续行按前导缩进右移）。
    pub wrap_hanging_indent: bool,
    /// 显示空白字符（空格点、Tab 箭头）。
    pub show_whitespace: bool,
    /// 行尾空白标记。
    pub show_trailing_whitespace: bool,
    /// 长行标尺开关。
    pub show_ruler: bool,
    /// 长行标尺列。
    pub ruler_column: usize,
    /// 字体连字开关（关闭 `calt`）。
    pub font_ligatures: bool,
    /// 字体回退链（主字体缺字时依次尝试）。
    pub font_fallbacks: Vec<String>,
    /// 当前行高亮开关。
    pub show_current_line: bool,
    /// Minimap 开关。
    pub show_minimap: bool,
    /// 光标是否闪烁（关闭后光标常亮）。
    pub cursor_blink: bool,
}

impl Default for EditorPrefs {
    fn default() -> Self {
        Self {
            font_family: "Maple Mono NF CN".to_string(),
            font_size: 14.0,
            line_height: 21.0,
            tab_width: 4,
            insert_spaces: true,
            word_wrap: false,
            wrap_hanging_indent: true,
            show_whitespace: false,
            show_trailing_whitespace: false,
            show_ruler: false,
            ruler_column: 80,
            font_ligatures: true,
            font_fallbacks: Vec::new(),
            show_current_line: true,
            show_minimap: false,
            cursor_blink: true,
        }
    }
}

/// 每帧可见逻辑行的布局（软换行后可能占多个视觉行）。
pub(crate) struct LineLayout {
    pub line: usize,
    /// 逻辑行在文档中的字节范围。
    pub start: usize,
    pub end: usize,
    /// 行内容（用于空白字符渲染等，避免渲染阶段再切片借文档）。
    pub text: String,
    /// 行内容（第一视觉行）左上角的窗口绝对坐标（已含 gutter 与滚动位移）。
    pub origin: Point<Pixels>,
    /// 带换行信息的整形结果；软换行关闭时只有一个视觉行。
    pub wrapped: WrappedLine,
    /// 各视觉行在行内文本中的字节范围；长度即视觉行数。
    pub rows: Vec<Range<usize>>,
    /// 悬挂缩进的续行右移像素（第 2 行起生效；0 = 不缩进）。
    pub continuation_indent: f32,
    /// 本逻辑行行首处的括号嵌套深度（彩虹括号着色起点）。
    pub bracket_depth_start: u32,
}

impl LineLayout {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        line: usize,
        start: usize,
        end: usize,
        text: String,
        origin: Point<Pixels>,
        wrapped: WrappedLine,
        continuation_indent: f32,
        bracket_depth_start: u32,
    ) -> Self {
        let rows = row_ranges(&wrapped);
        Self {
            line,
            start,
            end,
            text,
            origin,
            wrapped,
            rows,
            continuation_indent,
            bracket_depth_start,
        }
    }

    pub(crate) fn row_count(&self) -> usize {
        self.rows.len().max(1)
    }

    /// 该视觉行相对文本区左缘的 x 偏移（含悬挂缩进）。
    fn indent_for_row(&self, row: usize, _line_height: f32) -> Pixels {
        if row > 0 {
            px(self.continuation_indent)
        } else {
            px(0.)
        }
    }

    /// 行内字节偏移 → 视觉行号（行首偏移归下一行）。
    pub(crate) fn row_for_offset(&self, offset: usize) -> usize {
        let index = self.rows.partition_point(|row| row.start <= offset);
        index.saturating_sub(1).min(self.row_count() - 1)
    }

    /// 行内字节偏移在该视觉行上的 x（行首偏移特判为 0，而不是上一行末尾）。
    pub(crate) fn x_for_offset(&self, offset: usize, row: usize, line_height: f32) -> Pixels {
        let indent = self.indent_for_row(row, line_height);
        if row > 0 && self.rows.get(row).is_some_and(|r| r.start == offset) {
            return indent;
        }
        self.wrapped
            .position_for_index(offset, px(line_height))
            .map(|position| position.x)
            .unwrap_or(px(0.))
            + indent
    }

    /// 该视觉行的右边界 x（用于选区 / IME 跨行时的终点）。
    pub(crate) fn row_width(&self, row: usize, line_height: f32) -> Pixels {
        let indent = self.indent_for_row(row, line_height);
        let end = self
            .rows
            .get(row)
            .map(|r| r.end)
            .unwrap_or(self.wrapped.len());
        self.wrapped
            .position_for_index(end, px(line_height))
            .map(|position| position.x)
            .unwrap_or(px(0.))
            + indent
    }

    /// 行内坐标（x, 该视觉行内的 y）→ 行内字节偏移。
    pub(crate) fn index_for_point(&self, x: Pixels, row: usize, line_height: f32) -> usize {
        let indent = self.indent_for_row(row, line_height);
        let x = (x - indent).max(px(0.));
        let y = px(row as f32 * line_height);
        self.wrapped
            .closest_index_for_position(Point { x, y }, px(line_height))
            .unwrap_or_else(|index| index)
    }
}

/// 从 `WrappedLine` 的换行边界推导每个视觉行的字节范围。
fn row_ranges(wrapped: &WrappedLine) -> Vec<Range<usize>> {
    let len = wrapped.len();
    let mut starts = vec![0];
    for boundary in wrapped.wrap_boundaries() {
        let index = wrapped
            .runs()
            .get(boundary.run_ix)
            .and_then(|run| run.glyphs.get(boundary.glyph_ix))
            .map(|glyph| glyph.index);
        if let Some(index) = index
            && index > *starts.last().unwrap()
            && index < len
        {
            starts.push(index);
        }
    }
    starts
        .iter()
        .copied()
        .enumerate()
        .map(|(i, start)| start..starts.get(i + 1).copied().unwrap_or(len))
        .collect()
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

/// 编辑器状态快照（app 层统一底部状态栏读取；每次读取即时计算，开销极小）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorStatusSnapshot {
    pub path: Option<PathBuf>,
    pub line: usize,
    pub col: usize,
    pub language: String,
    pub encoding: String,
    pub eol: String,
    pub indent: String,
    pub line_count: usize,
    pub bytes: usize,
    /// 全文字符数（Unicode 标量，非字节）。
    pub chars: usize,
    /// 全文词数（按空白切分）。
    pub words: usize,
    /// 当前选区字符数（无选区为 0）。
    pub selection_chars: usize,
    pub dirty: bool,
}

/// Minimap 拖拽标记与空预览（拖拽只用手势，不显示额外浮层）。
#[derive(Clone)]
struct MinimapDrag;
struct MinimapGhost;
impl gpui::Render for MinimapGhost {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::div().size(gpui::px(0.))
    }
}

/// 文档词补全候选状态。
#[derive(Debug, Clone)]
pub struct CompletionState {
    items: Vec<String>,
    selected: usize,
    /// 被替换的前缀起点（打开补全时的光标位置）。
    start: usize,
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
    /// 逐行 diff 标记（0 无 / 1 新增 / 2 删除），供 gutter 画色条。
    pub(crate) line_diff: Vec<u8>,
    /// 文档词补全候选（Ctrl+Space 打开；Tab 接受、Esc 关闭、↑↓ 选择）。
    pub(crate) completion: Option<CompletionState>,
    /// 用户代码片段（前缀, 模板），由 app 层注入。
    pub(crate) snippets: Vec<(String, String)>,
    /// 平滑滚动的目标偏移（None = 无动画）、以及动画是否在跑。
    pub(crate) scroll_anim_target: Cell<Option<f32>>,
    pub(crate) scroll_animting: Cell<bool>,
    /// 软换行布局（每逻辑行几个视觉行 + 前缀和）。
    pub(crate) wrap: WrapLayout,
    /// 代码折叠状态（区间、已折叠集合、隐藏行）。
    pub(crate) folds: FoldState,
    /// 会话恢复 / 软换行开启前请求的首个可见逻辑行，等布局就绪后应用。
    pub(crate) pending_scroll_line: Option<usize>,
    /// 滚动条拖拽状态（跨帧）。
    pub(crate) scrollbar: ScrollbarState,
    pub(crate) is_dragging: Cell<bool>,
    /// Alt/Ctrl + 拖拽列选择的锚点：(逻辑行, 字符列)；None = 普通拖拽。
    pub(crate) column_anchor: Option<(usize, usize)>,
    /// 列选择是否真的拖动过（区分 Alt+单击加光标）。
    pub(crate) column_dragged: bool,
    pub(crate) dirty: bool,
    pub(crate) status_message: Option<String>,
    /// 是否在编辑器底部绘制自带的文件信息条（app 层统一底部状态栏时置 false，防双条）。
    pub(crate) show_info_bar: bool,
    /// 光标闪烁相位（定时器翻转；编辑 / 移动时复位为可见）。
    pub(crate) cursor_blink_on: Cell<bool>,
    /// 光标闪烁定时器任务（持有以保活，Drop 即取消）。
    pub(crate) blink_task: Option<gpui::Task<()>>,
    pub(crate) hl: highlight::LineHighlighter,
    /// 渲染层回写（paint 期间更新；IME / 命中测试读取）。
    pub(crate) layout: std::cell::RefCell<Option<std::rc::Rc<Vec<std::rc::Rc<LineLayout>>>>>,
    pub(crate) element_bounds: Cell<Option<gpui::Bounds<Pixels>>>,
    pub(crate) gutter_width: Cell<f32>,
    /// 单个等宽字符宽度（渲染层实测回写；长行标尺 / 悬挂缩进按此换算列 → 像素）。
    pub(crate) char_width: Cell<f32>,
    pub(crate) pairs: SmartPairs,
    pub(crate) prefs: EditorPrefs,
    /// 打开文件时检测到的缩进风格（覆盖全局 Tab 设置；None = 用全局）。
    pub(crate) detected_indent: Option<(usize, bool)>,
    /// 是否绘制行号列。
    pub(crate) show_line_numbers: bool,
    /// 查找 / 替换面板状态。
    pub(crate) search: search::SearchState,
    /// 查找 / 替换两个输入框（打开面板时创建）。
    pub(crate) search_inputs: Option<search_bar::SearchInputs>,
    /// 查询输入防抖任务（持有以保活；替换即取消上一轮，Drop 即取消）。
    pub(crate) search_debounce: Option<gpui::Task<()>>,
    /// 行级书签（每标签独立，gutter 圆点 + F2 导航）。
    pub(crate) bookmarks: nn_engine::Bookmarks,
    /// 多光标的附加光标（空 = 单光标）。主光标仍是 `sel`。
    /// Esc / 鼠标点击 / 撤销后清空；编辑命令按逆序应用到全部光标。
    pub(crate) extra_cursors: Vec<Selection>,
    /// 紧凑模式（工具箱内嵌输入）：隐藏行号槽与底部状态栏，只保留文本区。
    pub(crate) compact: bool,
    /// 只读（Git diff 等预览标签）：所有文本变更入口短路，光标移动 / 选择仍可用。
    pub(crate) read_only: bool,
    /// 最近一次 minimap 实际绘制的条数（自测断言用）。
    pub(crate) minimap_painted: std::cell::Cell<usize>,
    /// Minimap 行数据缓存：(文档修订号, 每行字符数)。
    /// 十万行文档逐帧重算字符数会明显拖慢渲染，故按修订号缓存。
    pub(crate) minimap_cache: std::cell::RefCell<Option<(u64, Vec<usize>)>>,
    /// 彩虹括号：各逻辑行行首的括号嵌套深度。
    ///
    /// 前缀有效：`depths[i]` 是第 i 行行首的深度，只保证 `0..depths.len()` 有效。
    /// 编辑时按编辑日志把受影响起点之后的部分截掉（`truncate`），需要更深的行时
    /// 再按行增量补算——否则每敲一个字都要整篇重扫（10MB 约 8ms）。
    pub(crate) bracket_depths: std::cell::RefCell<Vec<u32>>,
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
        let mut editor = Self {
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
            line_diff: Vec::new(),
            completion: None,
            snippets: Vec::new(),
            scroll_anim_target: Cell::new(None),
            scroll_animting: Cell::new(false),
            wrap: WrapLayout::default(),
            folds: FoldState::default(),
            pending_scroll_line: None,
            scrollbar: ScrollbarState::new(),
            is_dragging: Cell::new(false),
            column_anchor: None,
            column_dragged: false,
            dirty: false,
            status_message: None,
            show_info_bar: true,
            cursor_blink_on: Cell::new(true),
            blink_task: None,
            layout: std::cell::RefCell::new(None),
            element_bounds: Cell::new(None),
            gutter_width: Cell::new(44.0),
            char_width: Cell::new(8.0),
            pairs,
            prefs: EditorPrefs::default(),
            detected_indent: None,
            show_line_numbers: true,
            search: search::SearchState::default(),
            bookmarks: nn_engine::Bookmarks::default(),
            search_inputs: None,
            search_debounce: None,
            extra_cursors: Vec::new(),
            compact: false,
            read_only: false,
            minimap_painted: std::cell::Cell::new(0),
            minimap_cache: std::cell::RefCell::new(None),
            bracket_depths: std::cell::RefCell::new(Vec::new()),
        };
        // 光标闪烁：约 530ms 翻转可见性并重绘；编辑 / 移动时在下方钩子处复位为可见。
        editor
            .hl
            .set_palette(highlight::SyntaxPalette::from_theme(&editor.theme));
        editor.ensure_blink_task(cx);
        editor
    }

    /// 启动光标闪烁定时器（约 530ms 翻转一次）；已在运行则不重复启动。
    fn ensure_blink_task(&mut self, cx: &mut Context<Self>) {
        if self.blink_task.is_some() {
            return;
        }
        self.blink_task = Some(cx.spawn(async move |entity, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(530))
                    .await;
                if entity
                    .update(cx, |editor, cx| {
                        editor.cursor_blink_on.set(!editor.cursor_blink_on.get());
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    /// 应用「是否光标闪烁」：关闭时取消定时器并让光标常亮；开启时恢复定时器。
    pub fn set_cursor_blink(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.prefs.cursor_blink = enabled;
        if enabled {
            self.cursor_blink_on.set(true);
            self.ensure_blink_task(cx);
        } else {
            // 丢掉任务即取消；光标保持可见。
            self.blink_task = None;
            self.cursor_blink_on.set(true);
        }
        cx.notify();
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

    /// 手动切换语言模式（Change Language Mode）：切换 meta.language 并重建高亮器。
    /// 注入用户代码片段（前缀, 模板）；Tab 时按前缀展开。
    pub fn set_snippets(&mut self, snippets: Vec<(String, String)>, cx: &mut Context<Self>) {
        if self.snippets != snippets {
            self.snippets = snippets;
            cx.notify();
        }
    }

    pub fn set_language(&mut self, language: &'static Language, cx: &mut Context<Self>) {
        if language.id == self.meta.language.id {
            return;
        }
        self.meta.language = language;
        self.hl = highlight::LineHighlighter::new(language, self.theme.is_dark());
        self.hl
            .set_palette(highlight::SyntaxPalette::from_theme(&self.theme));
        self.wrap = WrapLayout::default();
        self.pending_scroll_line = None;
        cx.notify();
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        if self.theme != theme {
            let dark_changed = self.theme.is_dark() != theme.is_dark();
            self.theme = theme;
            if dark_changed {
                self.hl.set_dark(theme.is_dark());
            }
            self.hl
                .set_palette(highlight::SyntaxPalette::from_theme(&self.theme));
            cx.notify();
        }
    }

    pub fn set_status(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.status_message = Some(message.into());
        cx.notify();
    }

    /// 应用外观偏好（设置窗口 / 启动时从 Settings 注入）。
    pub fn set_prefs(&mut self, prefs: EditorPrefs, cx: &mut Context<Self>) {
        let cursor_blink = prefs.cursor_blink;
        let blink_changed = self.prefs.cursor_blink != cursor_blink;
        if self.prefs != prefs {
            self.prefs = prefs.clone();
            // 打开文件检测到的缩进覆盖全局 Tab 设置（换设置时不丢失）
            if let Some((width, spaces)) = self.detected_indent {
                self.prefs.tab_width = width.clamp(1, 8);
                self.prefs.insert_spaces = spaces;
            }
            self.mono_font = prefs.font_family;
            self.font_size = prefs.font_size.clamp(8.0, 48.0);
            self.line_height = (prefs.font_size.clamp(8.0, 48.0)
                * (prefs.line_height / prefs.font_size.max(1.0)))
            .max(prefs.font_size + 2.0);
            // 字体 / 行高 / 换行开关都会改变折行位置：让渲染层重新测量
            self.wrap = WrapLayout::default();
            self.pending_scroll_line = None;
            // 光标闪烁开关：启停定时器（其余偏好在渲染时读取，无需额外处理）。
            if blink_changed {
                self.set_cursor_blink(cursor_blink, cx);
            }
            cx.notify();
        }
    }

    pub fn prefs(&self) -> &EditorPrefs {
        &self.prefs
    }

    /// 构造成渲染 / 测量用的等宽 [`gpui::Font`]，按偏好应用连字与字体回退链。
    pub(crate) fn editor_font(&self) -> gpui::Font {
        let mut font = gpui::font(self.mono_font.clone());
        if !self.prefs.font_ligatures {
            font.features = FontFeatures::disable_ligatures();
        }
        if !self.prefs.font_fallbacks.is_empty() {
            font.fallbacks = Some(FontFallbacks::from_fonts(self.prefs.font_fallbacks.clone()));
        }
        font
    }

    /// 设置只读（预览标签用；不影响光标移动与选择）。
    pub fn set_read_only(&mut self, read_only: bool, cx: &mut Context<Self>) {
        if self.read_only != read_only {
            self.read_only = read_only;
            if read_only {
                self.marked_range = None;
            }
            cx.notify();
        }
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    pub fn set_show_line_numbers(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.show_line_numbers != show {
            self.show_line_numbers = show;
            cx.notify();
        }
    }

    /// 应用打开文件时检测到的缩进风格（覆盖全局 Tab 设置；`None` = 不覆盖）。
    pub fn set_detected_indent(&mut self, indent: Option<(usize, bool)>, cx: &mut Context<Self>) {
        if self.detected_indent == indent {
            return;
        }
        self.detected_indent = indent;
        if let Some((width, spaces)) = indent {
            self.prefs.tab_width = width.clamp(1, 8);
            self.prefs.insert_spaces = spaces;
        }
        // Tab 宽度会影响折叠级别与折行：让渲染层重新测量
        self.wrap = WrapLayout::default();
        self.pending_scroll_line = None;
        cx.notify();
    }

    /// 修剪全篇行尾空白（保存时按需调用，可撤销）。返回是否发生变化。
    pub fn trim_trailing_whitespace_all(&mut self, cx: &mut Context<Self>) -> bool {
        let saved = self.sel;
        self.sel = Selection {
            anchor: 0,
            head: self.doc.len_bytes(),
        };
        let now = self.now();
        let changed = self.edit_bool(cx, |doc, sel, history| {
            commands::trim_trailing_whitespace(doc, sel, history, now)
        });
        // 恢复原光标（钳到新长度），避免整篇保持选中
        let len = self.doc.len_bytes();
        self.sel = Selection {
            anchor: saved.anchor.min(len),
            head: saved.head.min(len),
        };
        self.sync_desired_col();
        if changed {
            cx.notify();
        }
        changed
    }

    /// 全文按查询替换（跨文件替换作用于已打开文件时走内存缓冲，可撤销）。
    /// 返回替换处数。
    pub fn replace_all_search(
        &mut self,
        query: &str,
        replacement: &str,
        opts: SearchOptions,
        cx: &mut Context<Self>,
    ) -> usize {
        let now = self.now();
        let count = nn_engine::replace_all_with_search(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            query,
            replacement,
            opts,
            now,
        );
        if count > 0 {
            self.dirty = true;
            self.invalidate_from_edit_log();
            cx.emit(EditorEvent::Changed);
            self.after_move(cx);
        }
        count
    }

    /// 紧凑模式：隐藏行号槽与状态栏（工具箱等内嵌编辑器用）。
    pub fn set_compact(&mut self, compact: bool, cx: &mut Context<Self>) {
        if self.compact != compact {
            self.compact = compact;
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

    /// 控制编辑器自带底部信息条的显示（app 层统一状态栏时置 false）。
    pub fn set_show_info_bar(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.show_info_bar != show {
            self.show_info_bar = show;
            cx.notify();
        }
    }

    /// 全文 (字符数, 词数)。
    ///
    /// 直接取 `TextDocument` 的增量计数（每次 insert/delete 维护，O(1)），
    /// 不再整文扫描：10MB 文档全量扫一次约 8ms，状态栏每帧都会调这里。
    /// 字符数按 Unicode 标量计且含空白（`char_count()` 是非空白口径，不用于显示）；
    /// 词数按空白切分。
    pub fn text_stats(&self) -> (usize, usize) {
        (self.doc.scalar_count(), self.doc.word_count())
    }

    /// 第 `line` 行行首的括号嵌套深度（彩虹括号用）。
    ///
    /// 深度表按行前缀增量构建：编辑时把受影响行之后的部分截掉
    /// （见 `invalidate_from_edit_log`），这里只补算到 `line` 为止，
    /// 不再整篇重扫（10MB 文档全扫约 8ms，每敲一个字都会触发）。
    pub(crate) fn bracket_depth_at_line(&self, line: usize) -> u32 {
        let mut depths = self.bracket_depths.borrow_mut();
        if depths.is_empty() {
            depths.push(0);
        }
        if line < depths.len() {
            return depths[line];
        }
        // 需要补算：从已算到的最后一行（depths.len()-1）扫到目标行。
        let mut depth = *depths.last().unwrap_or(&0);
        let start = self.doc.line_start(depths.len() - 1);
        let last_line = self.doc.line_count().saturating_sub(1);
        let end = self.doc.line_end(line.min(last_line));
        for c in self.doc.text_slice(start..end).chars() {
            match c {
                '(' | '[' | '{' => depth = depth.saturating_add(1),
                ')' | ']' | '}' => depth = depth.saturating_sub(1),
                '\n' => depths.push(depth),
                _ => {}
            }
        }
        // 目标行超过文档末尾（调用方越界）时补到目标下标，返回当前深度。
        while depths.len() <= line {
            depths.push(depth);
        }
        depths[line]
    }

    /// 当前编辑器状态快照（供 app 层统一底部状态栏读取）。
    pub fn status_snapshot(&self) -> EditorStatusSnapshot {
        let (line, col) = self.line_col();
        let (chars, words) = self.text_stats();
        let selection_chars = if self.sel.is_empty() {
            0
        } else {
            self.doc.text_slice(self.sel.range()).chars().count()
        };
        EditorStatusSnapshot {
            path: self.meta.path.clone(),
            line,
            col,
            language: self.meta.language.name.to_string(),
            encoding: self.meta.encoding.label().to_string(),
            eol: self.eol_label().to_string(),
            indent: self.indent_label(),
            line_count: self.doc.line_count(),
            bytes: self.doc.len_bytes(),
            chars,
            words,
            selection_chars,
            dirty: self.dirty,
        }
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
        self.extra_cursors.clear();
        self.column_anchor = None;
        self.column_dragged = false;
        self.dirty = false;
        self.hl.reset();
        self.wrap = WrapLayout::default();
        self.bracket_depths.borrow_mut().clear();
        self.pending_scroll_line = None;
        self.scroll.set_offset(0.0);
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
            self.hl
                .set_palette(highlight::SyntaxPalette::from_theme(&self.theme));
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
        self.extra_cursors.clear();
        self.column_anchor = None;
        self.column_dragged = false;
        self.dirty = true;
        self.hl.reset();
        self.bracket_depths.borrow_mut().clear();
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

    /// 切换保存时使用的换行符（内存文档始终为 LF）。
    pub fn set_eol(&mut self, eol: LineEnding, cx: &mut Context<Self>) {
        if self.meta.eol == eol {
            return;
        }
        self.meta.eol = eol;
        self.dirty = true;
        cx.emit(EditorEvent::Changed);
        cx.notify();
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
        // 编辑后光标立即恢复可见（避免闪烁相位导致编辑时看不到光标）。
        self.cursor_blink_on.set(true);
        // 性能埋点：记录编辑时刻，下一次绘制时结算「编辑 → 重绘」延迟。
        crate::perf::mark_edit();
        let log = self.doc.take_edit_log();
        if log.overflow {
            self.hl.reset();
            self.wrap.invalidate_all();
            self.bracket_depths.borrow_mut().clear();
            // 批量编辑（超上限）：折叠锚点无法逐条平移，按文本重算时会自然失效
            return;
        }
        // 折叠锚点随编辑平移：必须在重算区间之前应用，否则上方插入会让
        // 旧锚点指向别处（这正是「折叠区间不持久化」的根因）。
        for record in &log.records {
            let inserted = record.byte_delta > 0;
            self.folds
                .shift_anchors(record.offset, record.byte_delta, inserted);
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
        // 软换行行高表：把本批编辑的波及范围合并成一个区间做增量重测。
        // 撤销组 / 全部替换会产生多条 EditRecord，合并后只重测覆盖段，
        // 不再像原先那样退化为全文重测（10k 行约 0.4s）。
        self.wrap.note_edits(
            log.records
                .iter()
                .map(|record| (record.first_line, record.last_line, record.line_delta)),
        );
        // 彩虹括号深度表：受影响行及之后的行深度都可能变化，截掉重算。
        // 截到 start_line 而不是 start_line+1：删除换行时 start_line 行首
        // 本身可能被合并，多截一行最安全。
        self.bracket_depths.borrow_mut().truncate(start_line);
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

    /// 诊断：焦点是否在查找输入框里。
    pub fn search_input_focused(&self, window: &Window, cx: &App) -> bool {
        self.search_inputs
            .as_ref()
            .is_some_and(|inputs| inputs.query.read(cx).focus_handle(cx).is_focused(window))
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
        let row = (self.scroll.offset() / self.line_height).floor().max(0.0) as u64;
        self.wrap.row_to_line(row, self.doc.line_count()).0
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
        if self.prefs.word_wrap && !self.wrap.ready(true, self.doc.line_count()) {
            // 软换行布局尚未测量（首帧前）：先记下来，等 prepaint 换算视觉行
            self.pending_scroll_line = Some(line);
            self.scroll.set_offset(line as f32 * self.line_height);
        } else {
            let row = self.wrap.line_start_row(line);
            self.scroll.set_offset(row as f32 * self.line_height);
            self.pending_scroll_line = None;
        }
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
    /// 测试 / 自测用：直接撤销一步（不经按键链路，不影响焦点）。
    pub fn on_undo_for_test(&mut self, cx: &mut Context<Self>) {
        if let Some(anchor) = self.history.undo(&mut self.doc) {
            self.sel = Selection::collapsed(anchor);
            self.clear_extra_cursors();
            self.marked_range = None;
            self.dirty = true;
            self.invalidate_from_edit_log();
            cx.emit(EditorEvent::Changed);
            self.after_move(cx);
        }
    }

    pub fn set_cursor_for_test(&mut self, offset: usize, cx: &mut Context<Self>) {
        let offset = offset.min(self.doc.len_bytes());
        self.sel = Selection::collapsed(offset);
        self.sync_desired_col();
        cx.notify();
    }

    /// 把光标移动到指定字节偏移（导航历史恢复用）。
    pub fn set_cursor_offset(&mut self, offset: usize, cx: &mut Context<Self>) {
        let mut offset = offset.min(self.doc.len_bytes());
        while offset > 0 && !self.doc.is_char_boundary(offset) {
            offset -= 1;
        }
        self.sel = Selection::collapsed(offset);
        self.extra_cursors.clear();
        self.sync_desired_col();
        self.ensure_cursor_visible();
        cx.notify();
    }

    /// 选中指定字节范围并滚动到可见（工具面板 / 搜索结果跳转用）。
    pub fn set_selection_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        let start = range.start.min(self.doc.len_bytes());
        let end = range.end.min(self.doc.len_bytes()).max(start);
        self.sel = Selection {
            anchor: start,
            head: end,
        };
        self.extra_cursors.clear();
        self.column_anchor = None;
        self.column_dragged = false;
        self.sync_desired_col();
        self.ensure_cursor_visible();
        cx.notify();
    }

    /// 跳转到行 / 自测用：1 起行号的当前光标位置。
    pub fn line_col(&self) -> (usize, usize) {
        let head = self.sel.head.min(self.doc.len_bytes());
        (self.doc.line_of(head) + 1, self.doc.col_of(head) + 1)
    }

    /// 供 minimap 用：每逻辑行的 (字符数, 颜色)。
    ///
    /// 超长文档按 `MINIMAP_MAX_ROWS` 截断——缩略图只有几百条线，
    /// 把十万行全量算一遍没有意义，还会拖慢每帧。
    /// 颜色暂不取高亮结果（那需要高亮器暴露已缓存的 span，是额外开销，
    /// 而 2px 细线的颜色区分度有限），统一由渲染层用主题色着。
    /// 供 minimap 用：每行字符数（按文档修订号缓存，避免逐帧重算）。
    pub(crate) fn minimap_rows(&self) -> Vec<usize> {
        let epoch = self.doc.edit_epoch();
        let mut cache = self.minimap_cache.borrow_mut();
        if let Some((cached_epoch, rows)) = cache.as_ref()
            && *cached_epoch == epoch
        {
            return rows.clone();
        }
        let line_count = self.doc.line_count().min(minimap::MINIMAP_MAX_ROWS);
        let mut rows = Vec::with_capacity(line_count);
        for line in 0..line_count {
            let start = self.doc.line_start(line);
            let end = self.doc.line_end(line);
            rows.push(self.doc.text_slice(start..end).chars().count());
        }
        *cache = Some((epoch, rows.clone()));
        rows
    }

    /// 供 minimap 用：(首行视觉行号, 总视觉行数, 每行像素高)。
    ///
    /// 可见行数不在这里返回：它由渲染层按实际视口高度算（`view_h / line_height`）。
    pub(crate) fn minimap_viewport(&self) -> (u64, u64, f32) {
        let line_count = self.doc.line_count();
        let total = self.wrap.total_rows(line_count);
        let line_height = self.line_height.max(1.0);
        let first = (self.scroll.offset() / line_height).max(0.0) as u64;
        (first, total, line_height)
    }

    /// Minimap 视图：右侧竖条，用 canvas 直接画矩形。
    ///
    /// **为什么用 canvas 而不是 div 堆叠**：div 的 absolute 定位依赖父容器
    /// 高度已经解析出来，而 minimap 的高度又取决于布局结果——首帧拿不到、
    /// 之后也容易错位。canvas 的 paint 回调直接拿到真实 bounds，最可靠。
    fn render_minimap(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = self.theme;
        let editor = cx.entity();
        // prepaint 阶段取数据（此时文档与滚动状态已就绪），paint 阶段画
        let data = editor.clone();
        let canvas = gpui::canvas(
            move |bounds, _, cx| {
                let editor = data.read(cx);
                let chars = editor.minimap_rows();
                let (first_row, total_rows, line_height) = editor.minimap_viewport();
                let height = f32::from(bounds.size.height);
                let width = f32::from(bounds.size.width);
                let visible_rows = ((height / line_height).ceil() as u64 + 1).max(1);
                let lines = minimap::sample_lines(&chars, &[], height, width);
                let vp = minimap::viewport_box(first_row, visible_rows, total_rows, height);
                // 线厚随行距走：小文档行距被放大时，线也要跟着变粗，
                // 否则会是一排细线悬在大间距里，不像文本
                let stride = minimap::line_stride(chars.len(), height);
                let thickness = (stride - 1.0).clamp(1.0, 6.0);
                // 记录待绘条数（自测断言用）：非零说明 minimap 拿到了数据
                editor
                    .minimap_painted
                    .set(lines.iter().filter(|l| l.width > 0.5).count());
                // 叠加标记：搜索命中（右侧细条）+ 选区（蓝色细条），映射到缩略图 y。
                let total = chars.len();
                let mut markers: Vec<(f32, gpui::Rgba)> = Vec::new();
                if total > 0 {
                    if editor.search.open {
                        for m in editor.search.matches.iter().take(500) {
                            let line = editor.doc.line_of(m.start);
                            markers.push((
                                minimap::line_to_y(line, total, height),
                                gpui::rgba(editor.theme.search_match),
                            ));
                        }
                    }
                    if !editor.sel.is_empty() {
                        let range = editor.sel.range();
                        let start = editor.doc.line_of(range.start).min(total - 1);
                        let end = editor.doc.line_of(range.end).min(total - 1);
                        for line in start..=end.min(start + 2000) {
                            markers.push((
                                minimap::line_to_y(line, total, height),
                                gpui::rgba((editor.theme.blue << 8) | 0x80),
                            ));
                        }
                    }
                }
                (lines, vp, thickness, markers)
            },
            move |bounds, (lines, vp, thickness, markers), window, _| {
                // 底色（先铺满，再叠线条与视口框）
                window.paint_quad(gpui::fill(bounds, gpui::rgb(theme.surface)));
                let base_x = bounds.origin.x;
                let base_y = bounds.origin.y;
                let full = f32::from(bounds.size.width);
                for line in lines {
                    if line.width <= 0.5 {
                        continue;
                    }
                    window.paint_quad(gpui::fill(
                        gpui::Bounds::new(
                            gpui::point(base_x + gpui::px(2.), base_y + gpui::px(line.y)),
                            gpui::size(gpui::px(line.width), gpui::px(thickness)),
                        ),
                        gpui::rgb(theme.muted),
                    ));
                }
                // 标记：靠右的细横条，不遮挡左侧行密度
                for (y, color) in markers {
                    window.paint_quad(gpui::fill(
                        gpui::Bounds::new(
                            gpui::point(base_x + gpui::px(full * 0.55), base_y + gpui::px(y)),
                            gpui::size(gpui::px(full * 0.45), gpui::px(2.)),
                        ),
                        color,
                    ));
                }
                // 视口指示框
                window.paint_quad(gpui::fill(
                    gpui::Bounds::new(
                        gpui::point(base_x, base_y + gpui::px(vp.y)),
                        gpui::size(gpui::px(full), gpui::px(vp.height)),
                    ),
                    gpui::rgba(theme.selection),
                ));
            },
        )
        .w(gpui::px(minimap::MINIMAP_WIDTH))
        .h_full();
        // canvas 本身不接收事件，外面套一层 div 处理点击；
        // 该 div 用 size_full 撑满父容器，canvas 绝对定位铺满它。
        gpui::div()
            .id("minimap")
            .relative()
            .w(gpui::px(minimap::MINIMAP_WIDTH))
            .flex_none()
            .cursor(gpui::CursorStyle::PointingHand)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |editor, event: &gpui::MouseDownEvent, _, cx| {
                    // 阻止冒泡到编辑器容器的文本选择处理（否则拖缩略图会选中正文）。
                    cx.stop_propagation();
                    editor.scroll_from_minimap_y(f32::from(event.position.y));
                    cx.notify();
                }),
            )
            // 拖拽：按住后随鼠标在缩略图上的纵向位置持续滚动（点击即跳转，移动即拖拽）。
            .on_drag(MinimapDrag, |_, _, _, cx| cx.new(|_| MinimapGhost))
            .on_drag_move(
                cx.listener(|editor, event: &gpui::DragMoveEvent<MinimapDrag>, _, cx| {
                    cx.stop_propagation();
                    editor.scroll_from_minimap_y(f32::from(event.event.position.y));
                    cx.notify();
                }),
            )
            .child(gpui::div().absolute().size_full().child(canvas))
            .into_any_element()
    }
    /// 最近一次 minimap 实际绘制的线条数（0 = 没画出来，诊断用）。
    pub fn minimap_painted_lines(&self) -> usize {
        self.minimap_painted.get()
    }

    /// 按鼠标在 minimap 上的纵向位置滚动编辑区（点击 / 拖拽共用）。
    fn scroll_from_minimap_y(&mut self, absolute_y: f32) {
        let Some(bounds) = self.element_bounds.get() else {
            return;
        };
        let height = f32::from(bounds.size.height);
        if height <= 1.0 {
            return;
        }
        let local_y = absolute_y - f32::from(bounds.origin.y);
        let (_, total, line_height) = self.minimap_viewport();
        let visible = ((height / line_height).ceil() as u64 + 1).max(1);
        let row = minimap::row_for_click(local_y, height, total, visible);
        self.scroll.set_offset(row as f32 * line_height);
        self.scrollbar.note_activity();
    }

    /// 文档修订号（大纲等派生缓存用来判断是否需要重算）。
    pub fn edit_epoch(&self) -> u64 {
        self.doc.edit_epoch()
    }

    /// 光标所在逻辑行（0 起；渲染层画当前行高亮用）。
    pub fn cursor_line(&self) -> usize {
        self.doc.line_of(self.sel.head.min(self.doc.len_bytes()))
    }

    /// 当前是否有非空选区（右键菜单判断是否显示剪切 / 复制）。
    pub fn has_selection(&self) -> bool {
        !self.sel.is_empty()
    }

    /// 选中文本（无选区为空字符串；工具箱 / 面板取输入用）。
    pub fn selection_text(&self) -> String {
        if self.sel.is_empty() {
            String::new()
        } else {
            commands::selection_text(&self.doc, &self.sel)
        }
    }

    /// 在当前选区处插入文本（无选区即光标处），走正常编辑链路（可撤销）。
    pub fn insert_text_at_selection(&mut self, text: &str, cx: &mut Context<Self>) {
        let now = self.now();
        self.edit_all(cx, |doc, sel, history| {
            commands::insert_text(doc, sel, history, text, now);
        });
    }

    /// 右键菜单定位：点在选区内保留选区，否则把光标移到点击处。
    /// 坐标不在编辑区内返回 false，调用方不弹菜单。
    pub fn prepare_context_menu(
        &mut self,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(bounds) = self.element_bounds.get() else {
            return false;
        };
        if !bounds.contains(&position) {
            return false;
        }
        let offset = self.offset_at(position);
        if let Some(click) = context_click_selection(self.sel.range(), offset) {
            self.sel = Selection::collapsed(click);
            self.sync_desired_col();
            cx.notify();
        }
        true
    }

    /// 逻辑行数（跳转到行 / 自测）。
    pub fn line_count(&self) -> usize {
        self.doc.line_count()
    }

    /// 编辑内容区边界（拖拽落点换算等 app 层用途）。
    pub fn content_bounds(&self) -> Option<gpui::Bounds<Pixels>> {
        self.element_bounds.get()
    }

    /// 同步期望列（水平移动 / 鼠标定位后调用）。
    fn sync_desired_col(&self) {
        self.desired_col.set(self.doc.col_of(self.sel.head));
    }

    // ---- 滚动 ----

    /// 按当前宽度与字体测量每行折成几个视觉行（缓存到 `WrapLayout`）。
    ///
    /// 只在开关 / 宽度 / 文档修订变化时全量重测；测量使用常规字形，实际
    /// 绘制用高亮字形（等宽字体下换行点一致，偏差由渲染层 `fix_row_count` 修正）。
    pub(crate) fn ensure_wrap_layout(
        &mut self,
        enabled: bool,
        width: f32,
        char_width: f32,
        text_system: &WindowTextSystem,
    ) {
        let width = width.round();
        let line_count = self.doc.line_count();
        // 折叠区间随文档修订重算；隐藏行会同时影响行高表
        let folds_changed = self.folds.ensure(&self.doc, self.prefs.tab_width);
        let hidden = self.folds.hidden().to_vec();
        if !enabled {
            if self.wrap.is_enabled() || folds_changed {
                let hidden = if hidden.iter().any(|hidden| *hidden) {
                    hidden.as_slice()
                } else {
                    &[]
                };
                self.wrap.rebuild(false, width, Vec::new(), hidden);
            }
            return;
        }
        let first_measure = !self.wrap.is_enabled() || self.wrap.rows_len() == 0;
        let width_changed = (width - self.wrap.width()).abs() > 0.5;
        // 连续拖动窗口时宽度每帧都在变：先不测量，等稳定一帧再全量重测，
        // 期间沿用旧宽度的行高表（绘制也用旧宽度，避免行数/高度错位）。
        if width_changed && !first_measure && !self.wrap.width_stable(width) {
            return;
        }
        self.wrap.width_stable(width);

        let mismatch = self.wrap.rows_len() != line_count;
        let need_full = first_measure
            || width_changed
            || self.wrap.is_full_stale()
            || (mismatch && !self.wrap.has_pending_edit());
        // 绘制 / 测量共用同一套字形设置（常规字形测量；等宽字体下与高亮
        // 粗斜体的换行点一致，偏差由渲染层 fix_row_count 修正）。
        let font = self.editor_font();
        let font_px = px(self.font_size);
        let mut run = TextRun {
            len: 0,
            font,
            color: rgb(0xffffff).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        if need_full {
            let rows = self.measure_wrap_lines(
                0,
                line_count,
                text_system,
                width,
                char_width,
                font_px,
                &mut run,
            );
            self.wrap.rebuild(true, width, rows, &hidden);
            return;
        }
        if let Some(span) = self.wrap.take_pending_edit() {
            let measured = self.measure_wrap_lines(
                span.first,
                span.last.saturating_add(1),
                text_system,
                width,
                char_width,
                font_px,
                &mut run,
            );
            if !self.wrap.apply_edit(span, measured, line_count) {
                let rows = self.measure_wrap_lines(
                    0,
                    line_count,
                    text_system,
                    width,
                    char_width,
                    font_px,
                    &mut run,
                );
                self.wrap.rebuild(true, width, rows, &hidden);
            } else {
                self.wrap.set_hidden(&hidden);
            }
        } else if folds_changed {
            self.wrap.set_hidden(&hidden);
        }
    }

    /// 测量行区间 `[first, last)` 的视觉行数（`last` 不含）。
    #[allow(clippy::too_many_arguments)]
    fn measure_wrap_lines(
        &self,
        first: usize,
        last: usize,
        text_system: &WindowTextSystem,
        width: f32,
        char_width: f32,
        font_px: Pixels,
        run: &mut TextRun,
    ) -> Vec<u32> {
        let last = last.min(self.doc.line_count());
        let mut rows = Vec::with_capacity(last.saturating_sub(first));
        for line in first.min(last)..last {
            let text = self
                .doc
                .text_slice(self.doc.line_start(line)..self.doc.line_end(line));
            if text.is_empty() {
                rows.push(1);
                continue;
            }
            // 悬挂缩进：续行右移会占用宽度，测量时按缩进收窄折行宽度，
            // 保证每个视觉行都不超出文本区（与渲染层用同一 helper）。
            let indent = wrap::continuation_indent(
                self.prefs.wrap_hanging_indent,
                &text,
                self.prefs.tab_width,
                char_width,
                width,
            );
            run.len = text.len();
            let count = text_system
                .shape_text(
                    text.into(),
                    font_px,
                    std::slice::from_ref(run),
                    Some(px((width - indent).max(1.0))),
                    None,
                )
                .ok()
                .and_then(|wrapped| {
                    wrapped
                        .first()
                        .map(|line| (line.wrap_boundaries().len() + 1) as u32)
                })
                .unwrap_or(1);
            rows.push(count.max(1));
        }
        rows
    }

    fn content_height(&self) -> f32 {
        self.wrap.total_rows(self.doc.line_count()) as f32 * self.line_height
    }

    /// 让光标所在的**视觉行**保持可见（软换行后一行可能占多屏）。
    pub fn ensure_cursor_visible(&self) {
        let Some(bounds) = self.element_bounds.get() else {
            return;
        };
        let head = self.sel.head.min(self.doc.len_bytes());
        let line = self.doc.line_of(head);
        let line_start = self.doc.line_start(line);
        let row_in_line = if self.prefs.word_wrap {
            self.layout
                .borrow()
                .as_ref()
                .and_then(|layout| layout.iter().find(|entry| entry.line == line))
                .map(|entry| entry.row_for_offset(head.saturating_sub(line_start)) as u64)
                .unwrap_or(0)
        } else {
            0
        };
        let row = self.wrap.line_start_row(line) + row_in_line;
        let line_top = row as f32 * self.line_height;
        let line_bottom = line_top + self.line_height;
        let view_h = f32::from(bounds.size.height);
        let mut scroll = self.scroll.offset();
        if line_top < scroll {
            scroll = line_top;
        } else if line_bottom > scroll + view_h {
            scroll = line_bottom - view_h;
        }
        let scroll = scroll.clamp(0.0, (self.content_height() - view_h).max(0.0));
        if scroll != self.scroll.offset() {
            self.scrollbar.note_activity();
        }
        self.scroll.set_offset(scroll);
        self.ensure_cursor_visible_x(bounds);
    }

    /// 让光标在横向也保持可见（仅关闭软换行时；软换行下正文不横向溢出）。
    fn ensure_cursor_visible_x(&self, bounds: gpui::Bounds<Pixels>) {
        if self.prefs.word_wrap {
            return;
        }
        let head = self.sel.head.min(self.doc.len_bytes());
        let line = self.doc.line_of(head);
        let line_start = self.doc.line_start(line);
        let Some(entry) = self
            .layout
            .borrow()
            .as_ref()
            .and_then(|layout| layout.iter().find(|entry| entry.line == line).cloned())
        else {
            return;
        };
        let local = head.saturating_sub(line_start);
        let row = entry.row_for_offset(local);
        let cursor_x = f32::from(entry.x_for_offset(local, row, self.line_height));
        let text_width = (f32::from(bounds.size.width) - self.gutter_width.get()).max(1.0);
        let caret = self.char_width.get().max(1.0);
        let mut scroll_x = self.scroll.offset_x();
        if cursor_x < scroll_x {
            scroll_x = cursor_x;
        } else if cursor_x + caret > scroll_x + text_width {
            scroll_x = cursor_x + caret - text_width;
        }
        let scroll_x = scroll_x.clamp(0.0, self.scroll.max_x());
        if scroll_x != self.scroll.offset_x() {
            self.scrollbar.note_activity();
        }
        self.scroll.set_offset_x(scroll_x);
    }

    // ---- 鼠标 ----

    fn on_mouse_down(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        // gutter 折叠标记优先于光标定位
        if self.fold_marker_clicked(event.position, cx) {
            return;
        }
        let offset = self.offset_at(event.position);
        // 双击选词 / 三击选行：多击不进入拖拽，避免随后的 mouse move 把选区改回单点。
        if event.click_count >= 2 {
            self.is_dragging.set(false);
            self.column_anchor = None;
            self.column_dragged = false;
            self.clear_extra_cursors();
            let range = if event.click_count == 2 {
                cursor::word_range(&self.doc, offset)
            } else {
                Some(cursor::line_range(&self.doc, offset))
            };
            if let Some(range) = range {
                self.sel = Selection {
                    anchor: range.start,
                    head: range.end,
                };
                self.sync_desired_col();
                self.unfold_cursor_if_hidden();
                self.ensure_cursor_visible();
                cx.notify();
                return;
            }
            // 双击落在空行（没有词片段）：退回下面的普通单击定位。
        }
        // Alt / Ctrl（macOS 为 Cmd）单击 = 加光标，拖拽 = 列选择。
        // 按下时先只记录锚点；mouse up 时若没拖动过再按“加光标”处理。
        if event.modifiers.alt || event.modifiers.secondary() {
            let line = self.doc.line_of(offset);
            let visual = cursor::visual_col_of(
                &self.doc,
                line,
                self.doc.col_of(offset),
                self.prefs.tab_width,
            );
            self.column_anchor = Some((line, visual));
            self.column_dragged = false;
            self.is_dragging.set(true);
            cx.notify();
            return;
        }
        self.column_anchor = None;
        self.column_dragged = false;
        // 普通点击退出多光标 / 列选择模式
        self.clear_extra_cursors();
        self.is_dragging.set(true);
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
        if self.column_anchor.is_some() {
            self.autoscroll_for_drag(event.position);
            self.update_column_selection(event.position);
            cx.notify();
        } else if self.is_dragging.get() {
            self.autoscroll_for_drag(event.position);
            self.sel.head = self.offset_at(event.position);
            cx.notify();
        }
    }

    /// 按锚点与当前鼠标位置重算矩形列选区。
    ///
    /// 主选区取鼠标所在行（滚动跟随 / 状态栏行列显示都看它），其余行放进
    /// 附加光标；鼠标没有真正离开锚点时保持原选区不动（留给 Alt+单击加光标）。
    fn update_column_selection(&mut self, position: Point<Pixels>) {
        let Some((anchor_line, anchor_col)) = self.column_anchor else {
            return;
        };
        let offset = self.offset_at(position);
        let line = self.doc.line_of(offset);
        let visual = cursor::visual_col_of(
            &self.doc,
            line,
            self.doc.col_of(offset),
            self.prefs.tab_width,
        );
        if !self.column_dragged && (line, visual) == (anchor_line, anchor_col) {
            return;
        }
        self.column_dragged = true;
        let mut selections = cursor::column_selections(
            &self.doc,
            anchor_line,
            anchor_col,
            line,
            visual,
            self.prefs.tab_width,
        );
        if selections.is_empty() {
            return;
        }
        let start_line = anchor_line.min(line);
        let primary = line
            .saturating_sub(start_line)
            .min(selections.len().saturating_sub(1));
        self.sel = selections.remove(primary);
        self.extra_cursors = selections;
        self.dedupe_cursors();
        self.sync_desired_col();
    }

    /// 拖拽选择到达视口上下边缘时按距离滚动（每次 mouse move 前进 1–6 行）。
    ///
    /// GPUI 的 mouse move 只在鼠标移动时到达，因此这里不做定时器；用户继续
    /// 拖动时会持续滚动，松手即停。
    fn autoscroll_for_drag(&mut self, position: Point<Pixels>) {
        let Some(bounds) = self.element_bounds.get() else {
            return;
        };
        let view_h = f32::from(bounds.size.height);
        if view_h <= 0.0 {
            return;
        }
        let y = f32::from(position.y - bounds.origin.y);
        // 贴近上下边缘一行内即开始滚动（不必把鼠标拖出窗口）。
        let edge = self.line_height;
        let step = if y < edge {
            -self.line_height * ((edge - y) / self.line_height).ceil().clamp(1.0, 6.0)
        } else if y > view_h - edge {
            self.line_height
                * (((y - (view_h - edge)) / self.line_height)
                    .ceil()
                    .clamp(1.0, 6.0))
        } else {
            return;
        };
        let max_scroll = (self.content_height() - view_h).max(0.0);
        let scroll = (self.scroll.offset() + step).clamp(0.0, max_scroll);
        self.scroll.set_offset(scroll);
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.is_dragging.set(false);
        let Some((line, col)) = self.column_anchor.take() else {
            return;
        };
        let dragged = std::mem::replace(&mut self.column_dragged, false);
        if dragged {
            return;
        }
        // Alt/Ctrl + 单击（没有拖动）：在点击处加一个附加光标。
        let offset = cursor::offset_at_visual_col(&self.doc, line, col, self.prefs.tab_width);
        if !self
            .all_cursors()
            .iter()
            .any(|cursor| cursor.is_empty() && cursor.head == offset)
        {
            self.extra_cursors.push(Selection::collapsed(offset));
        }
        self.dedupe_cursors();
        self.sync_desired_col();
        self.ensure_cursor_visible();
        cx.notify();
    }

    fn on_scroll_wheel(
        &mut self,
        event: &ScrollWheelEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (mut dx, mut dy) = match event.delta {
            ScrollDelta::Lines(lines) => (
                lines.x * self.line_height * 3.0,
                lines.y * self.line_height * 3.0,
            ),
            ScrollDelta::Pixels(pixels) => (f32::from(pixels.x), f32::from(pixels.y)),
        };
        // Shift + 滚轮切换成横向滚动。注意：部分窗口管理器已经把 shift+滚轮
        // 翻译成横向 delta（x≠0）并同时上报 shift——此时不能覆盖 dx，否则横向
        // 滚动会被清成 0。
        if event.modifiers.shift && dx.abs() < f32::EPSILON {
            dx = dy;
            dy = 0.0;
        }
        let viewport = self
            .element_bounds
            .get()
            .map_or(0.0, |b| f32::from(b.size.height));
        let max_scroll = (self.content_height() - viewport).max(0.0);
        if dy.abs() > f32::EPSILON {
            // 纵向平滑滚动：朝目标偏移插值（连滚接续，不重启动画）。
            let base = self
                .scroll_anim_target
                .get()
                .unwrap_or_else(|| self.scroll.offset());
            self.animate_scroll_to(base - dy, max_scroll, cx);
        }
        if dx.abs() > f32::EPSILON && !self.prefs.word_wrap {
            let scroll_x = (self.scroll.offset_x() - dx).clamp(0.0, self.scroll.max_x());
            self.scroll.set_offset_x(scroll_x);
        }
        if dy.abs() > f32::EPSILON || (dx.abs() > f32::EPSILON && !self.prefs.word_wrap) {
            self.scrollbar.note_activity();
        }
        cx.notify();
    }

    /// 平滑滚动到目标偏移：约 16ms 一帧、每次逼近 25%，接近即吸附收尾。
    fn animate_scroll_to(&mut self, target: f32, max_scroll: f32, cx: &mut Context<Self>) {
        let target = target.clamp(0.0, max_scroll);
        self.scroll_anim_target.set(Some(target));
        if self.scroll_animting.get() {
            return; // 已有动画在跑，更新目标即可
        }
        self.scroll_animting.set(true);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(16))
                    .await;
                let done = this
                    .update(cx, |editor, cx| {
                        let Some(target) = editor.scroll_anim_target.get() else {
                            editor.scroll_animting.set(false);
                            return true;
                        };
                        let current = editor.scroll.offset();
                        let diff = target - current;
                        if diff.abs() < 0.5 {
                            editor.scroll.set_offset(target);
                            editor.scroll_anim_target.set(None);
                            editor.scroll_animting.set(false);
                        } else {
                            editor.scroll.set_offset(current + diff * 0.25);
                        }
                        cx.notify();
                        false
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    /// 窗口坐标 → 全局字节偏移（落在字素边界外时由引擎的光标函数规整）。
    fn offset_at(&self, position: Point<Pixels>) -> usize {
        let Some(bounds) = self.element_bounds.get() else {
            return 0;
        };
        let Some(layout) = self.layout.borrow().clone() else {
            return 0;
        };
        // y → 视觉行 → 逻辑行；x → 该视觉行内的字节偏移
        let local_y = f32::from(position.y - bounds.origin.y) + self.scroll.offset();
        let row = (local_y / self.line_height).floor().max(0.0) as u64;
        let (line, row_in_line) = self.wrap.row_to_line(row, self.doc.line_count());
        let Some(entry) = layout.iter().find(|entry| entry.line == line) else {
            return self.doc.line_start(line);
        };
        let row_in_line = (row_in_line as usize).min(entry.row_count() - 1);
        let x = position.x - entry.origin.x;
        let idx = entry.index_for_point(x, row_in_line, self.line_height);
        entry.start + idx.min(entry.end - entry.start)
    }

    // ---- 代码折叠 ----

    /// 折叠 / 展开当前光标所在的折叠区间。
    fn toggle_fold_at(&mut self, line: usize, cx: &mut Context<Self>, fold: bool) {
        let line_count = self.doc.line_count();
        self.folds.ensure(&self.doc, self.prefs.tab_width);
        let changed = if fold {
            self.folds.fold_at(line, line_count)
        } else {
            self.folds.unfold_at(line, line_count)
        };
        if changed {
            self.apply_fold_state(cx);
        }
    }

    fn apply_fold_state(&mut self, cx: &mut Context<Self>) {
        self.wrap.set_hidden(self.folds.hidden());
        self.ensure_cursor_visible();
        cx.notify();
    }

    fn on_fold_at_cursor(&mut self, _: &FoldAtCursor, _: &mut Window, cx: &mut Context<Self>) {
        let line = self.doc.line_of(self.sel.head.min(self.doc.len_bytes()));
        self.toggle_fold_at(line, cx, true);
    }

    fn on_unfold_at_cursor(&mut self, _: &UnfoldAtCursor, _: &mut Window, cx: &mut Context<Self>) {
        let line = self.doc.line_of(self.sel.head.min(self.doc.len_bytes()));
        self.toggle_fold_at(line, cx, false);
    }

    fn on_fold_all(&mut self, _: &FoldAll, _: &mut Window, cx: &mut Context<Self>) {
        self.folds.ensure(&self.doc, self.prefs.tab_width);
        if self.folds.folded_count() < self.folds_foldable_count() {
            self.folds.fold_all(self.doc.line_count());
            self.apply_fold_state(cx);
        }
    }

    fn on_unfold_all(&mut self, _: &UnfoldAll, _: &mut Window, cx: &mut Context<Self>) {
        self.folds.ensure(&self.doc, self.prefs.tab_width);
        if self.folds.folded_count() > 0 {
            self.folds.unfold_all(self.doc.line_count());
            self.apply_fold_state(cx);
        }
    }

    fn folds_foldable_count(&self) -> usize {
        (0..self.doc.line_count())
            .filter(|line| self.folds.start_at(*line).is_some())
            .count()
    }

    /// 折叠 / 展开诊断（真实窗口自测用）：(已折叠区间数, 隐藏行数)。
    pub fn fold_state(&self) -> (usize, usize) {
        (self.folds.folded_count(), self.folds.hidden_count())
    }

    /// 点击 gutter 的折叠标记时切换；返回是否消费了这次点击。
    fn fold_marker_clicked(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        if self.compact {
            return false;
        }
        let Some(bounds) = self.element_bounds.get() else {
            return false;
        };
        let x = f32::from(position.x - bounds.origin.x);
        // 折叠标记画在 gutter 最左侧（行号之前）
        if x < 0.0 || x > 14.0 {
            return false;
        }
        let local_y = f32::from(position.y - bounds.origin.y) + self.scroll.offset();
        let row = (local_y / self.line_height).floor().max(0.0) as u64;
        let line_count = self.doc.line_count();
        self.folds.ensure(&self.doc, self.prefs.tab_width);
        let (line, _) = self.wrap.row_to_line(row, line_count);
        if self.folds.start_at(line).is_some() && self.folds.toggle(line, line_count) {
            self.apply_fold_state(cx);
            return true;
        }
        false
    }

    // ---- 视图 ----

    /// 缩进说明：空格宽度或 Tab（打开时检测到的风格优先于全局）。
    /// 设置 gutter diff 标记（按逻辑行：0 无 / 1 新增 / 2 删除）。
    pub fn set_line_diff(&mut self, marks: Vec<u8>, cx: &mut Context<Self>) {
        if self.line_diff != marks {
            self.line_diff = marks;
            cx.notify();
        }
    }

    /// 清除 gutter diff 标记（离开 diff 来源的标签时）。
    pub fn clear_line_diff(&mut self, cx: &mut Context<Self>) {
        if !self.line_diff.is_empty() {
            self.line_diff.clear();
            cx.notify();
        }
    }

    /// 当前缩进单位（跟随检测到的/设置的缩进风格：空格 N 个或一个 Tab）。
    fn indent_unit(&self) -> String {
        if self.prefs.insert_spaces {
            " ".repeat(self.prefs.tab_width.clamp(1, 8))
        } else {
            "\t".to_string()
        }
    }

    fn indent_label(&self) -> String {
        if self.prefs.insert_spaces {
            format!("空格:{}", self.prefs.tab_width)
        } else {
            "Tab".to_string()
        }
    }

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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let status = self.status_message.clone();
        let (line, col) = self.line_col();
        let line_count = self.doc.line_count();
        let bytes = self.doc.len_bytes();
        let sticky_overlay: Option<gpui::Div> = if self.compact {
            None
        } else {
            let lines = nn_engine::sticky::sticky_lines(&self.doc, self.scroll_line(), 4);
            if lines.is_empty() {
                None
            } else {
                let left = self.gutter_width.get().max(0.0);
                let mut col = gpui::div()
                    .absolute()
                    .top(px(0.))
                    .left(px(left))
                    .right(px(0.))
                    .flex()
                    .flex_col()
                    .bg(rgb(self.theme.surface))
                    .text_size(px(11.))
                    .text_color(rgb(self.theme.muted))
                    .overflow_hidden();
                for line in lines {
                    let text = self
                        .doc
                        .text_slice(self.doc.line_start(line)..self.doc.line_end(line));
                    col = col.child(
                        gpui::div()
                            .px_2()
                            .h(px(self.line_height))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(text.trim_end().to_string()),
                    );
                }
                Some(col)
            }
        };
        let completion_overlay: Option<gpui::Div> = self.completion.as_ref().map(|state| {
            let theme = self.theme;
            let mut list = gpui::div()
                .absolute()
                .top(px(self.line_height * 2.0))
                .left(px(self.gutter_width.get().max(0.0) + 8.0))
                .w(px(260.))
                .p_1()
                .rounded(px(4.))
                .bg(rgb(theme.surface))
                .border_1()
                .border_color(rgb(theme.overlay))
                .shadow_lg()
                .flex()
                .flex_col();
            for (index, word) in state.items.iter().enumerate() {
                let selected = index == state.selected;
                list = list.child(
                    gpui::div()
                        .id(("completion", index))
                        .px_2()
                        .py_1()
                        .rounded(px(3.))
                        .bg(rgb(if selected {
                            theme.body_bg
                        } else {
                            theme.surface
                        }))
                        .text_size(px(12.))
                        .text_color(rgb(if selected { theme.blue } else { theme.fg }))
                        .cursor(CursorStyle::PointingHand)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |root, _: &MouseDownEvent, _window, cx| {
                                if let Some(state) = root.completion.as_mut() {
                                    state.selected = index;
                                }
                                root.accept_completion(cx);
                            }),
                        )
                        .child(word.clone()),
                );
            }
            list
        });
        let file_label = self
            .meta
            .path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "（未保存）".into());

        let search_bar = if self.search.open {
            let had_inputs = self.search_inputs.is_some();
            self.ensure_search_inputs(cx);
            // 首次打开时输入框是懒创建的：创建后立刻把焦点从编辑器移到查询框，
            // 否则第一帧之前输入的文字会落进文档（Enter 也会变成换行）。
            if !had_inputs {
                let focus = self.search_query_focus(cx);
                window.focus(&focus);
            }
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
            // 紧凑编辑器（工具箱 / Git 提交框）额外带 CompactEditor 标记，
            // 供键位表区分：Ctrl+Enter 等应落到面板动作而非编辑器行操作。
            .key_context(if self.compact {
                "CodeEditor CompactEditor"
            } else {
                "CodeEditor"
            })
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
            .on_action(cx.listener(Self::on_delete_word_back))
            .on_action(cx.listener(Self::on_delete_word_forward))
            .on_action(cx.listener(Self::on_delete_line))
            .on_action(cx.listener(Self::on_jump_to_matching_bracket))
            .on_action(cx.listener(Self::on_accept_ours))
            .on_action(cx.listener(Self::on_accept_theirs))
            .on_action(cx.listener(Self::on_completion))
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
            .on_action(cx.listener(Self::on_toggle_comment))
            .on_action(cx.listener(Self::on_toggle_block_comment))
            .on_action(cx.listener(Self::on_add_cursor_up))
            .on_action(cx.listener(Self::on_add_cursor_down))
            .on_action(cx.listener(Self::on_page_up))
            .on_action(cx.listener(Self::on_page_down))
            .on_action(cx.listener(Self::on_select_page_up))
            .on_action(cx.listener(Self::on_select_page_down))
            .on_action(cx.listener(Self::on_document_start))
            .on_action(cx.listener(Self::on_document_end))
            .on_action(cx.listener(Self::on_select_document_start))
            .on_action(cx.listener(Self::on_select_document_end))
            .on_action(cx.listener(Self::on_select_line))
            .on_action(cx.listener(Self::on_select_next_occurrence))
            .on_action(cx.listener(Self::on_select_all_occurrences))
            .on_action(cx.listener(Self::on_transform_upper))
            .on_action(cx.listener(Self::on_transform_lower))
            .on_action(cx.listener(Self::on_transform_title))
            .on_action(cx.listener(Self::on_transform_camel))
            .on_action(cx.listener(Self::on_transform_pascal))
            .on_action(cx.listener(Self::on_transform_snake))
            .on_action(cx.listener(Self::on_transform_kebab))
            .on_action(cx.listener(Self::on_transform_constant))
            .on_action(cx.listener(Self::on_sort_lines))
            .on_action(cx.listener(Self::on_sort_lines_desc))
            .on_action(cx.listener(Self::on_sort_lines_ignore_case))
            .on_action(cx.listener(Self::on_sort_lines_by_length))
            .on_action(cx.listener(Self::on_join_lines))
            .on_action(cx.listener(Self::on_insert_line_below))
            .on_action(cx.listener(Self::on_insert_line_above))
            .on_action(cx.listener(Self::on_delete_to_line_end))
            .on_action(cx.listener(Self::on_delete_to_line_start))
            .on_action(cx.listener(Self::on_transpose_chars))
            .on_action(cx.listener(Self::on_dedupe_lines))
            .on_action(cx.listener(Self::on_reverse_lines))
            .on_action(cx.listener(Self::on_remove_blank_lines))
            .on_action(cx.listener(Self::on_trim_trailing_whitespace))
            .on_action(cx.listener(Self::on_tabs_to_spaces))
            .on_action(cx.listener(Self::on_spaces_to_tabs))
            .on_action(cx.listener(Self::on_find))
            .on_action(cx.listener(Self::on_find_next))
            .on_action(cx.listener(Self::on_find_prev))
            .on_action(cx.listener(Self::on_replace))
            .on_action(cx.listener(Self::on_replace_all))
            .on_action(cx.listener(Self::on_escape))
            .on_action(cx.listener(Self::on_toggle_case))
            .on_action(cx.listener(Self::on_toggle_regex))
            .on_action(cx.listener(Self::on_toggle_whole_word))
            .on_action(cx.listener(Self::on_fold_at_cursor))
            .on_action(cx.listener(Self::on_unfold_at_cursor))
            .on_action(cx.listener(Self::on_fold_all))
            .on_action(cx.listener(Self::on_unfold_all))
            .on_action(cx.listener(Self::on_toggle_bookmark))
            .on_action(cx.listener(Self::on_next_bookmark))
            .on_action(cx.listener(Self::on_prev_bookmark))
            .text_size(px(self.font_size))
            .font_family(self.mono_font.clone())
            .line_height(px(self.line_height))
            .child({
                let minimap = self.prefs.show_minimap.then(|| self.render_minimap(cx));
                // 横排：编辑区（flex_1 占满剩余）+ minimap（固定 64px）。
                // 不能只靠 absolute 叠层——minimap 需要真实高度来算采样条数。
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    // 裁剪到编辑区自身范围：正文按 scroll 平移绘制，向上滚出视口的
                    // 整行 / 半行（含当前行高亮、选区色带）会画到 bounds 之上，
                    // gpui 默认 overflow=Visible 不裁剪，便溢出到上方的标签栏。
                    // 这里显式 overflow_hidden，让绘制被 content_mask 夹在本行内。
                    .overflow_hidden()
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w(px(0.))
                            .min_h(px(0.))
                            .child(element::EditorElement {
                                editor: cx.entity(),
                            })
                            // Sticky scroll：视口首行所嵌套的祖先行钉在顶部覆盖层。
                            .children(sticky_overlay)
                            // 文档词补全浮层。
                            .children(completion_overlay)
                            // 横向滚动条：与纵向一样是覆盖式，仅在正文超宽时显示。
                            // 放在不含 minimap 的包装层上，避免横条压到缩略图。
                            .child(crate::scrollbar::Scrollbar::horizontal(
                                self.scroll.clone(),
                                self.scrollbar.clone(),
                                &theme,
                            )),
                    )
                    .children(minimap)
                    .child(crate::scrollbar::Scrollbar::vertical(
                        self.scroll.clone(),
                        self.scrollbar.clone(),
                        &theme,
                    ))
            })
            .children(search_bar)
            .when(!self.compact && self.show_info_bar, |editor| {
                editor.child(
                    // 三段式布局：左=文件路径（超长省略）｜中=行列居中｜右=语言/编码/行尾/缩进/大小
                    // 左右两栏都是 flex_1（等宽），中间行列才能落在整条的几何中心。
                    div()
                        .flex()
                        .items_center()
                        .px_2()
                        .h(px(22.))
                        .text_size(px(11.))
                        .text_color(rgb(theme.muted))
                        .bg(rgb(theme.surface))
                        // 左侧：文件路径
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_1()
                                .min_w(px(0.))
                                .gap_2()
                                .overflow_hidden()
                                .child(
                                    div()
                                        .min_w(px(0.))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .child(file_label),
                                )
                                .children(
                                    status
                                        .or_else(|| self.dirty.then(|| "已修改".to_string()))
                                        .map(|message| {
                                            div()
                                                .flex_none()
                                                .whitespace_nowrap()
                                                .text_color(rgb(theme.blue))
                                                .child(message)
                                        }),
                                ),
                        )
                        // 中间：行列（左右两侧等宽，故此处居中于整条）
                        .child(
                            div()
                                .flex_none()
                                .whitespace_nowrap()
                                .child(format!("行 {line}, 列 {col}")),
                        )
                        // 右侧：语言 · 编码 · 行尾 · 缩进 · 大小
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .flex_1()
                                .min_w(px(0.))
                                .gap_3()
                                .whitespace_nowrap()
                                .child(self.meta.language.name.to_string())
                                .child(self.meta.encoding.label().to_string())
                                .child(self.eol_label().to_string())
                                .child(self.indent_label())
                                .child(format!("{line_count} 行 · {bytes} B")),
                        ),
                )
            })
    }
}

// ---------------------------------------------------------------------------
// 键盘动作（全部委托 nn-engine；本层只做收尾与滚动跟随）
// ---------------------------------------------------------------------------

impl CodeEditor {
    /// 光标移动收尾：同步期望列（水平移动）、光标行可见。
    fn after_move(&mut self, cx: &mut Context<Self>) {
        self.cursor_blink_on.set(true);
        self.unfold_cursor_if_hidden();
        self.sync_desired_col();
        self.ensure_cursor_visible();
        cx.notify();
    }

    /// 光标因移动 / 搜索 / 撤销落入折叠区时自动展开（否则光标不可见）。
    pub(crate) fn unfold_cursor_if_hidden(&mut self) -> bool {
        if self.folds.folded_count() == 0 {
            return false;
        }
        self.folds.ensure(&self.doc, self.prefs.tab_width);
        let line = self.doc.line_of(self.sel.head.min(self.doc.len_bytes()));
        if self.folds.unfold_containing(line, self.doc.line_count()) {
            self.wrap.set_hidden(self.folds.hidden());
            return true;
        }
        false
    }

    /// 垂直移动收尾：保留期望列。
    fn after_vertical_move(&mut self, cx: &mut Context<Self>) {
        self.unfold_cursor_if_hidden();
        self.ensure_cursor_visible();
        cx.notify();
    }

    /// 文本变更命令的统一执行器：跑引擎命令，再按 EditLog 失效高亮。
    fn edit(
        &mut self,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut TextDocument, &mut Selection, &mut History),
    ) {
        if self.read_only {
            return;
        }
        run(&mut self.doc, &mut self.sel, &mut self.history);
        self.dirty = true;
        self.invalidate_from_edit_log();
        cx.emit(EditorEvent::Changed);
        self.after_move(cx);
    }

    /// `edit` 的布尔变体：命令无实际变化时不标脏、不发事件。
    fn edit_bool(
        &mut self,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut TextDocument, &mut Selection, &mut History) -> bool,
    ) -> bool {
        if self.read_only {
            return false;
        }
        let changed = run(&mut self.doc, &mut self.sel, &mut self.history);
        if changed {
            self.dirty = true;
            self.invalidate_from_edit_log();
            cx.emit(EditorEvent::Changed);
            self.after_move(cx);
        }
        changed
    }

    /// 多光标编辑：把命令按光标**逆序**（偏移降序）应用到每个光标，
    /// 逆序保证先编辑后面的光标、前面光标的偏移不被位移污染。
    /// 各编辑同一毫秒记录，History 会并成一个事务（一次 Ctrl+Z 全撤）。
    fn edit_all(
        &mut self,
        cx: &mut Context<Self>,
        mut run: impl FnMut(&mut TextDocument, &mut Selection, &mut History),
    ) {
        if self.read_only {
            return;
        }
        if self.extra_cursors.is_empty() {
            self.edit(cx, run);
            return;
        }
        let now = self.now();
        let _ = now;
        // 收集全部光标并按 start 降序排序
        let mut cursors: Vec<Selection> = std::iter::once(self.sel)
            .chain(self.extra_cursors.iter().copied())
            .collect();
        cursors.sort_by_key(|sel| std::cmp::Reverse(sel.start()));
        let mut results: Vec<(usize, Selection)> = Vec::with_capacity(cursors.len());
        for mut cursor in cursors {
            run(&mut self.doc, &mut cursor, &mut self.history);
            results.push((cursor.start(), cursor));
        }
        // 升序回填：第一个是主光标
        results.sort_by_key(|(start, _)| *start);
        let (starts, sels): (Vec<_>, Vec<_>) = results.into_iter().map(|(_, sel)| sel).fold(
            (Vec::new(), Vec::new()),
            |(mut starts, mut sels), sel| {
                starts.push(sel.start());
                sels.push(sel);
                (starts, sels)
            },
        );
        let _ = starts;
        let mut sels = sels;
        self.sel = sels.remove(0);
        self.extra_cursors = sels;
        // 同一位置的光标去重（编辑后可能重合）
        self.dedupe_cursors();
        self.dirty = true;
        self.invalidate_from_edit_log();
        cx.emit(EditorEvent::Changed);
        self.after_move(cx);
    }

    /// 去掉与主光标或彼此重合的附加光标。
    /// 多光标行操作：所有光标均塌缩（无选区）时才走按行映射的批量实现。
    fn multi_line_ready(&self) -> bool {
        !self.read_only
            && !self.extra_cursors.is_empty()
            && self.all_cursors().iter().all(|sel| sel.is_empty())
    }

    /// 用多光标引擎函数执行编辑，并统一回收光标 / 脏标记 / 重绘。
    fn multi_line_op(
        &mut self,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut TextDocument, &mut [Selection], &mut History),
    ) {
        if self.read_only {
            return;
        }
        let mut cursors = self.all_cursors();
        run(&mut self.doc, &mut cursors, &mut self.history);
        cursors.sort_by_key(|sel| sel.start());
        let mut sels = cursors;
        self.sel = sels.remove(0);
        self.extra_cursors = sels;
        self.dedupe_cursors();
        self.dirty = true;
        self.invalidate_from_edit_log();
        cx.emit(EditorEvent::Changed);
        self.after_move(cx);
    }

    fn dedupe_cursors(&mut self) {
        let primary = self.sel.start();
        let mut seen = std::collections::HashSet::from([primary]);
        self.extra_cursors.retain(|cursor| {
            let key = cursor.start();
            seen.insert(key)
        });
    }

    /// 全部光标（主光标在前）。
    pub(crate) fn all_cursors(&self) -> Vec<Selection> {
        std::iter::once(self.sel)
            .chain(self.extra_cursors.iter().copied())
            .collect()
    }

    /// 附加光标数（0 = 单光标）。
    pub fn extra_cursor_count(&self) -> usize {
        self.extra_cursors.len()
    }

    /// 在光标下方 / 上方同列添加一个光标（Ctrl+Alt+↑/↓）。
    ///
    /// 基准取全部光标中最靠下 / 最靠上的那一个，连续按可以不断扩展列。
    fn add_cursor_vertically(&mut self, down: bool, cx: &mut Context<Self>) {
        let col = self.desired_col.get();
        let col = if self.sel.is_empty() {
            col
        } else {
            self.doc.col_of(self.sel.head)
        };
        let base_line = self
            .all_cursors()
            .into_iter()
            .map(|sel| self.doc.line_of(sel.head))
            .max()
            .unwrap_or(0);
        let base_line_up = self
            .all_cursors()
            .into_iter()
            .map(|sel| self.doc.line_of(sel.head))
            .min()
            .unwrap_or(0);
        let base_line = if down { base_line } else { base_line_up };
        let line_count = self.doc.line_count();
        let target_line = if down {
            base_line + 1
        } else {
            base_line.saturating_sub(1)
        };
        if target_line >= line_count || target_line == base_line {
            return;
        }
        let offset = self.doc.offset_at_col(target_line, col);
        self.extra_cursors.push(Selection::collapsed(offset));
        self.dedupe_cursors();
        self.after_move(cx);
        cx.notify();
    }

    /// 清空附加光标（Esc / 鼠标点击 / 撤销后）。
    fn clear_extra_cursors(&mut self) {
        if !self.extra_cursors.is_empty() {
            self.extra_cursors.clear();
        }
    }

    /// Esc：关闭查找面板并把焦点还给编辑区。
    fn on_escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        if self.completion.take().is_some() {
            cx.notify();
            return;
        }
        if !self.extra_cursors.is_empty() {
            // 多光标优先于查找面板：Esc 先收起附加光标
            self.clear_extra_cursors();
            self.column_anchor = None;
            self.column_dragged = false;
            cx.notify();
            return;
        }
        if self.search.open {
            self.close_search(cx);
            window.focus(&self.focus_handle.clone());
        }
    }

    fn on_add_cursor_up(&mut self, _: &AddCursorUp, _: &mut Window, cx: &mut Context<Self>) {
        self.add_cursor_vertically(false, cx);
    }

    fn on_add_cursor_down(&mut self, _: &AddCursorDown, _: &mut Window, cx: &mut Context<Self>) {
        self.add_cursor_vertically(true, cx);
    }

    // ---- 翻页 / 文档边界 / 选行 / 选中下一个相同词 ----

    /// 视口可容纳的逻辑行数（至少 1；PageUp/PageDown 用）。
    fn page_lines(&self) -> usize {
        let view_h = self
            .element_bounds
            .get()
            .map(|bounds| f32::from(bounds.size.height))
            .unwrap_or(self.line_height * 20.0);
        ((view_h / self.line_height).floor() as usize)
            .saturating_sub(1)
            .max(1)
    }

    fn move_pages(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        let lines = self.page_lines();
        let col = self.desired_col.get();
        let mut cursors = self.all_cursors();
        for cursor in &mut cursors {
            if down {
                commands::move_page_down(&self.doc, cursor, lines, col, extend);
            } else {
                commands::move_page_up(&self.doc, cursor, lines, col, extend);
            }
        }
        self.sel = cursors.remove(0);
        self.extra_cursors = cursors;
        self.dedupe_cursors();
        self.after_vertical_move(cx);
    }

    fn move_to_document_edge(&mut self, end: bool, extend: bool, cx: &mut Context<Self>) {
        let mut cursors = self.all_cursors();
        for cursor in &mut cursors {
            if end {
                commands::move_document_end(&self.doc, cursor, extend);
            } else {
                commands::move_document_start(cursor, extend);
            }
        }
        self.sel = cursors.remove(0);
        self.extra_cursors = cursors;
        self.dedupe_cursors();
        self.after_move(cx);
    }

    fn on_page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_pages(false, false, cx);
    }

    fn on_page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_pages(true, false, cx);
    }

    fn on_select_page_up(&mut self, _: &SelectPageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_pages(false, true, cx);
    }

    fn on_select_page_down(&mut self, _: &SelectPageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_pages(true, true, cx);
    }

    fn on_document_start(&mut self, _: &DocumentStart, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to_document_edge(false, false, cx);
    }

    fn on_document_end(&mut self, _: &DocumentEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to_document_edge(true, false, cx);
    }

    fn on_select_document_start(
        &mut self,
        _: &SelectDocumentStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_to_document_edge(false, true, cx);
    }

    fn on_select_document_end(
        &mut self,
        _: &SelectDocumentEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.move_to_document_edge(true, true, cx);
    }

    fn on_select_line(&mut self, _: &SelectLine, _: &mut Window, cx: &mut Context<Self>) {
        let mut cursors = self.all_cursors();
        for cursor in &mut cursors {
            commands::select_line(&self.doc, cursor);
        }
        self.sel = cursors.remove(0);
        self.extra_cursors = cursors;
        self.dedupe_cursors();
        self.sync_desired_col();
        self.after_move(cx);
    }

    /// Ctrl+D：无选区时选中光标所在词，再按一次把下一个相同文本加入多光标。
    fn on_select_all_occurrences(
        &mut self,
        _: &SelectAllOccurrences,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 无选区时先选中光标处词；再把全部同词命中一次性变成多光标。
        let text = if self.sel.is_empty() {
            let Some(range) = cursor::word_range(&self.doc, self.sel.head) else {
                return;
            };
            self.sel = Selection {
                anchor: range.start,
                head: range.end,
            };
            self.doc.text_slice(range)
        } else {
            self.doc.text_slice(self.sel.range())
        };
        if text.is_empty() {
            return;
        }
        let opts = SearchOptions {
            case_sensitive: true,
            ..Default::default()
        };
        let mut cursors: Vec<Selection> =
            nn_engine::search::find_all_with_search(&self.doc, &text, opts)
                .into_iter()
                .map(|range| Selection {
                    anchor: range.start,
                    head: range.end,
                })
                .collect();
        if cursors.is_empty() {
            self.after_move(cx);
            return;
        }
        self.sel = cursors.remove(0);
        self.extra_cursors = cursors;
        self.dedupe_cursors();
        self.sync_desired_col();
        self.unfold_cursor_if_hidden();
        self.ensure_cursor_visible();
        cx.notify();
    }

    fn on_select_next_occurrence(
        &mut self,
        _: &SelectNextOccurrence,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sel.is_empty() {
            self.clear_extra_cursors();
            let Some(range) = cursor::word_range(&self.doc, self.sel.head) else {
                return;
            };
            self.sel = Selection {
                anchor: range.start,
                head: range.end,
            };
            self.sync_desired_col();
            self.unfold_cursor_if_hidden();
            self.ensure_cursor_visible();
            cx.notify();
            return;
        }
        let text = self.doc.text_slice(self.sel.range());
        if text.is_empty() {
            return;
        }
        let cursors = self.all_cursors();
        let max_end = cursors.iter().map(|cursor| cursor.end()).max().unwrap_or(0);
        let existing: std::collections::HashSet<(usize, usize)> = cursors
            .iter()
            .map(|cursor| (cursor.start(), cursor.end()))
            .collect();
        let opts = SearchOptions {
            case_sensitive: true,
            ..Default::default()
        };
        let next = nn_engine::search::find_all_with_search(&self.doc, &text, opts)
            .into_iter()
            .find(|range| range.start >= max_end && !existing.contains(&(range.start, range.end)));
        let Some(next) = next else {
            return;
        };
        self.extra_cursors.push(self.sel);
        self.sel = Selection {
            anchor: next.start,
            head: next.end,
        };
        self.dedupe_cursors();
        self.unfold_cursor_if_hidden();
        self.ensure_cursor_visible();
        cx.notify();
    }

    // ---- 文本变换 ----

    fn on_transform_upper(&mut self, _: &TransformUpper, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::transform_case(doc, sel, history, commands::CaseMode::Upper, now)
        });
    }

    fn on_transform_lower(&mut self, _: &TransformLower, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::transform_case(doc, sel, history, commands::CaseMode::Lower, now)
        });
    }

    fn on_transform_title(&mut self, _: &TransformTitle, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::transform_case(doc, sel, history, commands::CaseMode::Title, now)
        });
    }

    fn on_transform_camel(&mut self, _: &TransformCamel, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::transform_case(doc, sel, history, commands::CaseMode::Camel, now)
        });
    }

    fn on_transform_pascal(&mut self, _: &TransformPascal, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::transform_case(doc, sel, history, commands::CaseMode::Pascal, now)
        });
    }

    fn on_transform_snake(&mut self, _: &TransformSnake, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::transform_case(doc, sel, history, commands::CaseMode::Snake, now)
        });
    }

    fn on_transform_kebab(&mut self, _: &TransformKebab, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::transform_case(doc, sel, history, commands::CaseMode::Kebab, now)
        });
    }

    fn on_transform_constant(
        &mut self,
        _: &TransformConstant,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::transform_case(doc, sel, history, commands::CaseMode::Constant, now)
        });
    }

    fn on_sort_lines(&mut self, _: &SortLines, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::sort_lines(doc, sel, history, now)
        });
    }

    fn on_sort_lines_desc(&mut self, _: &SortLinesDesc, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::sort_lines_with(doc, sel, history, now, commands::SortMode::Descending)
        });
    }

    fn on_sort_lines_ignore_case(
        &mut self,
        _: &SortLinesIgnoreCase,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::sort_lines_with(doc, sel, history, now, commands::SortMode::IgnoreCase)
        });
    }

    fn on_sort_lines_by_length(
        &mut self,
        _: &SortLinesByLength,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::sort_lines_with(doc, sel, history, now, commands::SortMode::ByLength)
        });
    }

    fn on_join_lines(&mut self, _: &JoinLines, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::join_lines(doc, sel, history, now)
        });
    }

    fn on_insert_line_below(
        &mut self,
        _: &InsertLineBelow,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::insert_line_below(doc, sel, history, now)
        });
    }

    fn on_insert_line_above(
        &mut self,
        _: &InsertLineAbove,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::insert_line_above(doc, sel, history, now)
        });
    }

    fn on_delete_to_line_end(
        &mut self,
        _: &DeleteToLineEnd,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::delete_to_line_end(doc, sel, history, now)
        });
    }

    fn on_delete_to_line_start(
        &mut self,
        _: &DeleteToLineStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::delete_to_line_start(doc, sel, history, now)
        });
    }

    fn on_transpose_chars(&mut self, _: &TransposeChars, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::transpose_chars(doc, sel, history, now)
        });
    }

    fn on_dedupe_lines(&mut self, _: &DedupeLines, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::dedupe_lines(doc, sel, history, now)
        });
    }

    fn on_reverse_lines(&mut self, _: &ReverseLines, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::reverse_lines(doc, sel, history, now)
        });
    }

    fn on_remove_blank_lines(
        &mut self,
        _: &RemoveBlankLines,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::remove_blank_lines(doc, sel, history, now)
        });
    }

    fn on_trim_trailing_whitespace(
        &mut self,
        _: &TrimTrailingWhitespace,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::trim_trailing_whitespace(doc, sel, history, now)
        });
    }

    fn on_tabs_to_spaces(&mut self, _: &TabsToSpaces, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        let width = self.prefs.tab_width;
        self.edit_bool(cx, |doc, sel, history| {
            commands::tabs_to_spaces(doc, sel, history, width, now)
        });
    }

    fn on_spaces_to_tabs(&mut self, _: &SpacesToTabs, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        let width = self.prefs.tab_width;
        self.edit_bool(cx, |doc, sel, history| {
            commands::spaces_to_tabs(doc, sel, history, width, now)
        });
    }

    fn on_backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        let pairs = self.pairs.clone();
        self.edit_all(cx, |doc, sel, history| {
            commands::smart_backspace(doc, sel, history, &pairs, now);
        });
    }

    fn on_delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        self.edit_all(cx, |doc, sel, history| {
            commands::delete_forward(doc, sel, history, now);
        });
    }

    fn on_delete_word_back(&mut self, _: &DeleteWordBack, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        self.edit_all(cx, |doc, sel, history| {
            commands::delete_word_left(doc, sel, history, now);
        });
    }

    fn on_delete_word_forward(
        &mut self,
        _: &DeleteWordForward,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self.now();
        self.edit_all(cx, |doc, sel, history| {
            commands::delete_word_right(doc, sel, history, now);
        });
    }

    fn on_delete_line(&mut self, _: &DeleteLine, _: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        // 同行多光标只保留一个，避免同一行被删两次。
        let mut seen = std::collections::HashSet::new();
        let mut cursors: Vec<Selection> = self
            .all_cursors()
            .into_iter()
            .filter(|sel| seen.insert(self.doc.line_of(sel.head)))
            .collect();
        self.sel = cursors.remove(0);
        self.extra_cursors = cursors;
        let now = self.now();
        self.edit_all(cx, |doc, sel, history| {
            commands::delete_line(doc, sel, history, now);
        });
    }

    fn on_accept_ours(&mut self, _: &AcceptOurs, _: &mut Window, cx: &mut Context<Self>) {
        self.resolve_conflict(true, cx);
    }

    fn on_accept_theirs(&mut self, _: &AcceptTheirs, _: &mut Window, cx: &mut Context<Self>) {
        self.resolve_conflict(false, cx);
    }

    /// 把光标所在冲突区块整块替换为 ours 或 theirs 那一侧的内容。
    fn resolve_conflict(&mut self, ours: bool, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let now = self.now();
        self.edit(cx, |doc, sel, history| {
            let text = doc.text_slice(0..doc.len_bytes());
            let Some(region) = nn_engine::conflict::conflict_regions(&text)
                .into_iter()
                .find(|region| region.start <= sel.head && sel.head <= region.end)
            else {
                return;
            };
            let keep = if ours {
                doc.text_slice(region.ours.clone())
            } else {
                doc.text_slice(region.theirs.clone())
            };
            commands::replace_range(doc, sel, history, region.start..region.end, &keep, now);
        });
    }

    fn on_completion(&mut self, _: &Completion, _: &mut Window, cx: &mut Context<Self>) {
        let Some((start, _prefix)) = nn_engine::completion::word_prefix(&self.doc, self.sel.head)
        else {
            self.status_message = Some("光标前没有可补全的词".into());
            self.completion = None;
            cx.notify();
            return;
        };
        let items = nn_engine::completion::complete(&self.doc, self.sel.head, 20);
        if items.is_empty() {
            self.status_message = Some("没有匹配的补全候选".into());
            self.completion = None;
            cx.notify();
            return;
        }
        self.completion = Some(CompletionState {
            items,
            selected: 0,
            start,
        });
        cx.notify();
    }

    /// 接受补全（Tab）：用候选替换前缀；返回是否处理。
    fn accept_completion(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(state) = self.completion.take() else {
            return false;
        };
        let Some(word) = state.items.get(state.selected).cloned() else {
            return false;
        };
        let now = self.now();
        let end = self.sel.head.min(self.doc.len_bytes());
        let start = state.start.min(end);
        self.edit(cx, |doc, sel, history| {
            commands::replace_range(doc, sel, history, start..end, &word, now);
        });
        true
    }

    /// 补全列表上下移动；返回是否处理（列表打开时）。
    fn move_completion(&mut self, delta: i32, cx: &mut Context<Self>) -> bool {
        let Some(state) = self.completion.as_mut() else {
            return false;
        };
        if state.items.is_empty() {
            return false;
        }
        let len = state.items.len() as i64;
        state.selected = ((state.selected as i64 + i64::from(delta)).rem_euclid(len)) as usize;
        cx.notify();
        true
    }

    fn on_jump_to_matching_bracket(
        &mut self,
        _: &JumpToMatchingBracket,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 光标紧邻括号时跳到配对的另一半（Ctrl+Shift+M；Ctrl+Shift+\ 留给上下分屏）。
        if let Some((open, close)) = bracket_match::matching_bracket(&self.doc, self.sel.head) {
            let target = if self.sel.head == open { close } else { open };
            self.sel = Selection::collapsed(target);
            self.clear_extra_cursors();
            self.after_move(cx);
        }
    }

    fn on_left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        let mut cursors = self.all_cursors();
        for cursor in &mut cursors {
            commands::move_left(&self.doc, cursor, false);
        }
        self.sel = cursors.remove(0);
        self.extra_cursors = cursors;
        self.after_move(cx);
    }

    fn on_right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        let mut cursors = self.all_cursors();
        for cursor in &mut cursors {
            commands::move_right(&self.doc, cursor, false);
        }
        self.sel = cursors.remove(0);
        self.extra_cursors = cursors;
        self.after_move(cx);
    }

    fn on_up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if self.move_completion(-1, cx) {
            return;
        }
        let col = self.desired_col.get();
        let mut cursors = self.all_cursors();
        for cursor in &mut cursors {
            commands::move_up(&self.doc, cursor, col, false);
        }
        self.sel = cursors.remove(0);
        self.extra_cursors = cursors;
        self.after_vertical_move(cx);
    }

    fn on_down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        if self.move_completion(1, cx) {
            return;
        }
        let col = self.desired_col.get();
        let mut cursors = self.all_cursors();
        for cursor in &mut cursors {
            commands::move_down(&self.doc, cursor, col, false);
        }
        self.sel = cursors.remove(0);
        self.extra_cursors = cursors;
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
        let mut cursors = self.all_cursors();
        for cursor in &mut cursors {
            commands::move_smart_home(&self.doc, cursor, false);
        }
        self.sel = cursors.remove(0);
        self.extra_cursors = cursors;
        self.after_move(cx);
    }

    fn on_end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        commands::move_end(&self.doc, &mut self.sel, false);
        self.after_move(cx);
    }

    fn on_select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        let mut cursors = self.all_cursors();
        for cursor in &mut cursors {
            commands::move_smart_home(&self.doc, cursor, true);
        }
        self.sel = cursors.remove(0);
        self.extra_cursors = cursors;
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
        let unit = self.indent_unit();
        self.edit_all(cx, |doc, sel, history| {
            commands::enter(doc, sel, history, now);
            commands::auto_indent_with(doc, sel, history, &unit, now);
        });
    }

    fn on_tab(&mut self, _: &TabKey, _: &mut Window, cx: &mut Context<Self>) {
        if self.accept_completion(cx) {
            return;
        }
        let now = self.now();
        let width = self.prefs.tab_width;
        let snippets = self.snippets.clone();
        self.edit_all(cx, |doc, sel, history| {
            // 前缀命中片段 → 展开（并选中首个占位符）；否则普通缩进。
            if nn_engine::snippets::expand(doc, sel, history, &snippets, now) {
                return;
            }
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
        if self.read_only {
            return;
        }
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        let now = self.now();
        if self.extra_cursors.is_empty() {
            self.edit(cx, |doc, sel, history| {
                commands::paste(doc, sel, history, &text, now);
            });
            return;
        }
        // 矩形（列）粘贴：多光标 + 多行剪贴板 → 第 i 行给第 i 个光标（按起点降序应用）。
        let mut cursors: Vec<Selection> = std::iter::once(self.sel)
            .chain(self.extra_cursors.iter().copied())
            .collect();
        commands::paste_rectangular(&mut self.doc, &mut cursors, &mut self.history, &text, now);
        cursors.sort_by_key(|sel| sel.start());
        let mut sels = cursors;
        self.sel = sels.remove(0);
        self.extra_cursors = sels;
        self.dedupe_cursors();
        self.dirty = true;
        self.invalidate_from_edit_log();
        cx.emit(EditorEvent::Changed);
        self.after_move(cx);
    }

    fn on_cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let cursors = self.all_cursors();
        let has_selection = cursors.iter().any(|sel| !sel.is_empty());
        let now = self.now();
        if has_selection {
            // 有选区：复制非空选区并删除（多光标各删自己的选区）。
            let pieces: Vec<String> = cursors
                .iter()
                .filter(|sel| !sel.is_empty())
                .map(|sel| commands::selection_text(&self.doc, sel))
                .collect();
            cx.write_to_clipboard(ClipboardItem::new_string(pieces.join("\n")));
            self.edit_all(cx, |doc, sel, history| {
                if !sel.is_empty() {
                    let range = sel.range();
                    commands::delete_range(doc, sel, history, range, now);
                }
            });
        } else {
            // 空选区：整行剪切（复制整行含换行，末行不含额外换行）。
            let pieces: Vec<String> = cursors
                .iter()
                .map(|sel| {
                    let range = cursor::line_range(&self.doc, sel.head);
                    self.doc.text_slice(range)
                })
                .collect();
            cx.write_to_clipboard(ClipboardItem::new_string(pieces.join("\n")));
            self.edit_all(cx, |doc, sel, history| {
                let range = cursor::line_range(doc, sel.head);
                commands::delete_range(doc, sel, history, range, now);
            });
        }
    }

    fn on_copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        // 空选区复制整行（含换行），有选区复制选区；多光标按行拼接。
        let pieces: Vec<String> = self
            .all_cursors()
            .iter()
            .map(|sel| {
                if sel.is_empty() {
                    let range = cursor::line_range(&self.doc, sel.head);
                    self.doc.text_slice(range)
                } else {
                    commands::selection_text(&self.doc, sel)
                }
            })
            .collect();
        if pieces.iter().any(|piece| !piece.is_empty()) {
            cx.write_to_clipboard(ClipboardItem::new_string(pieces.join("\n")));
        }
    }

    /// 保存快捷键：UI 不落盘，推事件给 app 层。
    fn on_save(&mut self, _: &Save, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::Save);
    }

    fn on_undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        // 引擎返回撤销/重做后的光标锚点，必须回写选区——否则光标停在
        // 旧偏移上，后续按文档长度取值会越界
        if let Some(anchor) = self.history.undo(&mut self.doc) {
            self.sel = Selection::collapsed(anchor);
            self.clear_extra_cursors();
            self.marked_range = None;
            self.dirty = true;
            self.invalidate_from_edit_log();
            cx.emit(EditorEvent::Changed);
            self.after_move(cx);
        }
    }

    fn on_redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        // 引擎返回撤销/重做后的光标锚点，必须回写选区——否则光标停在
        // 旧偏移上，后续按文档长度取值会越界
        if let Some(anchor) = self.history.redo(&mut self.doc) {
            self.sel = Selection::collapsed(anchor);
            self.clear_extra_cursors();
            self.marked_range = None;
            self.dirty = true;
            self.invalidate_from_edit_log();
            cx.emit(EditorEvent::Changed);
            self.after_move(cx);
        }
    }

    fn on_toggle_block_comment(
        &mut self,
        _: &ToggleBlockComment,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((open, close)) = self.meta.language.block_comment() else {
            self.set_status("当前语言不支持块注释", cx);
            return;
        };
        let now = self.now();
        self.edit_bool(cx, |doc, sel, history| {
            commands::toggle_block_comment(doc, sel, history, open, close, now)
        });
    }

    fn on_move_lines_up(&mut self, _: &MoveLinesUp, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        if self.multi_line_ready() {
            self.multi_line_op(cx, |doc, cursors, history| {
                commands::move_lines_up_multi(doc, cursors, history, now)
            });
        } else {
            self.edit(cx, |doc, sel, history| {
                commands::move_lines_up(doc, sel, history, now);
            });
        }
    }

    fn on_move_lines_down(&mut self, _: &MoveLinesDown, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        if self.multi_line_ready() {
            self.multi_line_op(cx, |doc, cursors, history| {
                commands::move_lines_down_multi(doc, cursors, history, now)
            });
        } else {
            self.edit(cx, |doc, sel, history| {
                commands::move_lines_down(doc, sel, history, now);
            });
        }
    }

    fn on_duplicate_lines(&mut self, _: &DuplicateLines, _: &mut Window, cx: &mut Context<Self>) {
        let now = self.now();
        if self.multi_line_ready() {
            self.multi_line_op(cx, |doc, cursors, history| {
                commands::duplicate_lines_multi(doc, cursors, history, now)
            });
        } else {
            self.edit(cx, |doc, sel, history| {
                commands::duplicate_lines(doc, sel, history, now);
            });
        }
    }

    fn on_toggle_comment(&mut self, _: &ToggleComment, _: &mut Window, cx: &mut Context<Self>) {
        let Some(prefix) = self.meta.language.line_comment else {
            self.status_message = Some("当前语言没有行注释语法".into());
            cx.notify();
            return;
        };
        let now = self.now();
        // 多光标：同一行只保留一个光标（否则同行两次切换会互相抵消）。
        if !self.extra_cursors.is_empty() {
            let mut seen = std::collections::HashSet::new();
            let mut cursors: Vec<Selection> = self
                .all_cursors()
                .into_iter()
                .filter(|sel| seen.insert(self.doc.line_of(sel.head)))
                .collect();
            self.sel = cursors.remove(0);
            self.extra_cursors = cursors;
        }
        self.edit_all(cx, |doc, sel, history| {
            commands::toggle_line_comment(doc, sel, history, prefix, now);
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
        KeyBinding::new("secondary-backspace", DeleteWordBack, C),
        KeyBinding::new("secondary-delete", DeleteWordForward, C),
        KeyBinding::new("secondary-shift-k", DeleteLine, C),
        // 跳转到配对括号（Ctrl+Shift+M）。
        // 不能用 Ctrl+Shift+\：那是应用级「上下分屏」键位，且编辑器上下文
        // 更深会把它盖掉（VL5 曾误绑 secondary-shift-| 导致上下分屏失效）。
        KeyBinding::new("secondary-shift-m", JumpToMatchingBracket, C),
        // 冲突解决：接受当前分支 / 传入分支一侧（光标需在冲突块内）。
        KeyBinding::new("secondary-alt-1", AcceptOurs, C),
        KeyBinding::new("secondary-alt-2", AcceptTheirs, C),
        KeyBinding::new("secondary-space", Completion, C),
        KeyBinding::new("left", Left, C),
        KeyBinding::new("right", Right, C),
        KeyBinding::new("up", Up, C),
        KeyBinding::new("down", Down, C),
        KeyBinding::new("pageup", PageUp, C),
        KeyBinding::new("pagedown", PageDown, C),
        KeyBinding::new("shift-pageup", SelectPageUp, C),
        KeyBinding::new("shift-pagedown", SelectPageDown, C),
        // 文档边界（Home/End 已用于行首尾）
        KeyBinding::new("secondary-home", DocumentStart, C),
        KeyBinding::new("secondary-end", DocumentEnd, C),
        KeyBinding::new("secondary-shift-home", SelectDocumentStart, C),
        KeyBinding::new("secondary-shift-end", SelectDocumentEnd, C),
        KeyBinding::new("secondary-l", SelectLine, C),
        // 选中下一个相同词（首次按下选中光标处词）
        KeyBinding::new("secondary-d", SelectNextOccurrence, C),
        KeyBinding::new("secondary-shift-l", SelectAllOccurrences, C),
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
        KeyBinding::new("secondary-/", ToggleComment, C),
        // 块注释（Shift+/ 的字符是 "?"，两种写法都绑以适配平台）
        KeyBinding::new("secondary-shift-/", ToggleBlockComment, C),
        KeyBinding::new("secondary-shift-?", ToggleBlockComment, C),
        // 合并行 / 上下插入空行 / 删除到行首尾（转置字符仅菜单，避免与 Ctrl+T 跳符号冲突）
        KeyBinding::new("secondary-j", JoinLines, C),
        // 紧凑编辑器（工具箱 / Git 提交框）里的 Ctrl+Enter 属于面板动作
        // （运行 / 提交），不能被编辑器的「向下插入行」抢走。
        KeyBinding::new(
            "secondary-enter",
            InsertLineBelow,
            Some("CodeEditor && !CompactEditor"),
        ),
        KeyBinding::new("secondary-shift-enter", InsertLineAbove, C),
        KeyBinding::new("secondary-u", DeleteToLineStart, C),
        KeyBinding::new("secondary-k", DeleteToLineEnd, C),
        // 多光标：Ctrl+Alt+↑/↓ 在上下方同列加光标
        KeyBinding::new("secondary-alt-up", AddCursorUp, C),
        KeyBinding::new("secondary-alt-down", AddCursorDown, C),
        KeyBinding::new("secondary-f", Find, C),
        KeyBinding::new("escape", Escape, C),
        // 查找导航（与菜单同名命令共用实现）
        KeyBinding::new("f3", FindNext, C),
        KeyBinding::new("shift-f3", FindPrev, C),
        // 代码折叠：xkb 的键名是 bracketleft/right，部分平台按字符上报
        // Shift + 方括号的 keysym 变成 brace，key 是 "{" / "}"（见 gpui
        // `platform/linux/platform.rs` 的 `Keystroke::from_xkb`），因此要绑字符；
        // 名称写法保留，供其他平台 / 输入法匹配。
        KeyBinding::new("secondary-shift-{", FoldAtCursor, C),
        KeyBinding::new("secondary-shift-}", UnfoldAtCursor, C),
        KeyBinding::new("secondary-shift-bracketleft", FoldAtCursor, C),
        KeyBinding::new("secondary-shift-bracketright", UnfoldAtCursor, C),
        KeyBinding::new("secondary-shift-[", FoldAtCursor, C),
        KeyBinding::new("secondary-shift-]", UnfoldAtCursor, C),
        // 面板打开时在输入框里按 Enter / Shift+Enter（上下文 SearchBar）
        KeyBinding::new("enter", FindNext, Some("SearchBar")),
        KeyBinding::new("shift-enter", FindPrev, Some("SearchBar")),
        // 书签：Ctrl+F2 切换 / F2 下一个 / Shift+F2 上一个
        KeyBinding::new("secondary-f2", ToggleBookmark, C),
        KeyBinding::new("f2", NextBookmark, C),
        KeyBinding::new("shift-f2", PrevBookmark, C),
    ]
}

/// 右键落点后的选区决策：点在当前选区内 → 保持原选区（`None`）；
/// 否则把光标折叠到点击处（`Some(offset)`）。抽成纯函数便于测试。
fn context_click_selection(selection: std::ops::Range<usize>, offset: usize) -> Option<usize> {
    if selection.is_empty() || !selection.contains(&offset) {
        Some(offset)
    } else {
        None
    }
}

/// 计算每个逻辑行行首处的括号嵌套深度（`(`/`[`/`{` 加深，`)`/`]`/`}` 减浅）。
///
/// 仅按字符统计（不区分字符串/注释中的括号），作为彩虹括号着色的起点；
/// 流式遍历 rope 分块，避免整文复制。返回长度 = 行数（首行深度为 0）。
///
/// 生产代码走 `CodeEditor::bracket_depth_at_line` 的行前缀增量路径；
/// 全量版本只在测试里做交叉校验（增量结果必须与全量一致）。
#[cfg(test)]
fn compute_bracket_depths(doc: &TextDocument) -> Vec<u32> {
    let mut depths: Vec<u32> = Vec::with_capacity(doc.line_count());
    depths.push(0);
    let mut depth: u32 = 0;
    for chunk in doc.text_chunks() {
        for c in chunk.chars() {
            match c {
                '(' | '[' | '{' => depth = depth.saturating_add(1),
                ')' | ']' | '}' => depth = depth.saturating_sub(1),
                '\n' => depths.push(depth),
                _ => {}
            }
        }
    }
    depths
}
