//! 编辑区渲染：虚拟化多行绘制（仅 shape 可见行）。
//!
//! 行高恒定（M0 无软换行）：第 `n` 行的 y = `n * line_height - scroll_y`，
//! 可见范围直接由滚动位置算出，无需行高表。

use std::ops::Range;

use gpui::{
    App, Bounds, Element, ElementId, ElementInputHandler, Entity, GlobalElementId, Hsla,
    InspectorElementId, LayoutId, Pixels, ShapedLine, Style, TextRun, Window, fill, point,
    prelude::*, px, relative, rgb, rgba,
};

use super::{CodeEditor, LineLayout};

pub(crate) struct PreparedLine {
    pub(crate) line: usize,
    pub(crate) shaped: ShapedLine,
    pub(crate) number: ShapedLine,
}

pub(crate) struct PrepaintState {
    pub(crate) lines: Vec<PreparedLine>,
}

pub(crate) struct EditorElement {
    pub editor: Entity<CodeEditor>,
}

impl IntoElement for EditorElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        Some("code-editor-area".into())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        // 撑满父容器（flex_1），高度即视口高度；内容按 scroll_y 虚拟化绘制
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let (line_count, line_height, font_size, scroll_y, mono_font, theme) = {
            let e = self.editor.read(cx);
            (
                e.doc.line_count(),
                e.line_height,
                e.font_size,
                e.scroll.offset(),
                e.mono_font.clone(),
                e.theme,
            )
        };

        // 视口高度钳制滚动（窗口缩小时 scroll_y 可能越界）
        let view_h = f32::from(bounds.size.height).max(line_height);
        let max_scroll = (line_count as f32 * line_height - view_h).max(0.0);
        let scroll_y = scroll_y.min(max_scroll);

        let first =
            ((scroll_y / line_height).floor().max(0.0) as usize).min(line_count.saturating_sub(1));
        let visible_rows = (view_h / line_height).ceil() as usize + 1;
        let last = (first + visible_rows).min(line_count - 1);

        // gutter 宽度：按行号位数用等宽 "0" 的实测宽度
        let digits = format!("{}", line_count.max(1)).len();
        let mono = gpui::font(mono_font);
        let muted_run = [TextRun {
            len: 1,
            font: mono.clone(),
            color: rgb(theme.muted).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        }];
        let font_px = px(font_size);
        let zero = window
            .text_system()
            .shape_line("0".into(), font_px, &muted_run, None);
        let show_line_numbers = self.editor.read(cx).show_line_numbers;
        let gutter_w = if show_line_numbers {
            zero.width * (digits.max(2) as f32) + px(28.)
        } else {
            px(8.)
        };

        let mut lines = Vec::with_capacity(last - first + 1);
        let mut layouts: Vec<LineLayout> = Vec::with_capacity(last - first + 1);
        let text_x = bounds.origin.x + gutter_w;
        let top = bounds.origin.y;

        self.editor.update(cx, |editor, _| {
            // 渲染层回写滚动上限与钳制后的位置：滚动条据此计算滑块
            editor.scroll.set_max(max_scroll);
            editor.scroll.set_offset(scroll_y);
            editor.element_bounds.set(Some(bounds));
            editor.gutter_width.set(f32::from(gutter_w));
        });

        for line in first..=last {
            let y = top + px(line as f32 * line_height - scroll_y);
            // 高亮 + 文本（一次 update 内完成，避免重复借用）
            let (content, runs) = self.editor.update(cx, |editor, _| {
                let content = editor
                    .doc
                    .text_slice(editor.doc.line_start(line)..editor.doc.line_end(line));
                let spans = editor.hl.highlight(line, |l| {
                    editor
                        .doc
                        .text_slice(editor.doc.line_start(l)..editor.doc.line_end(l))
                });
                let runs = spans_to_runs(&spans, &mono, theme.fg);
                (content, runs)
            });
            let shaped = window
                .text_system()
                .shape_line(content.into(), font_px, &runs, None);
            let number_text = format!("{:>width$}", line + 1, width = digits.max(2));
            let mut number_run = muted_run.clone();
            number_run[0].len = number_text.len();
            let number =
                window
                    .text_system()
                    .shape_line(number_text.into(), font_px, &number_run, None);
            layouts.push(LineLayout {
                line,
                origin: point(text_x, y),
                shaped: shaped.clone(),
            });
            lines.push(PreparedLine {
                line,
                shaped,
                number,
            });
        }

        self.editor.update(cx, |editor, _| {
            *editor.layout.borrow_mut() = Some(std::rc::Rc::new(layouts));
        });

        PrepaintState { lines }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.editor.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );

        let show_line_numbers = self.editor.read(cx).show_line_numbers;
        let search = self.editor.read(cx).search.clone();
        let (focused, theme, line_height, scroll_y, gutter_w, head, head_line, sel, marked) = {
            let e = self.editor.read(cx);
            let head = e.sel.head.min(e.doc.len_bytes());
            (
                e.focus_handle.is_focused(window),
                e.theme,
                e.line_height,
                e.scroll.offset(),
                px(e.gutter_width.get()),
                head,
                e.doc.line_of(head),
                e.sel.range(),
                e.marked_range.clone(),
            )
        };

        window.paint_quad(fill(bounds, rgb(theme.body_bg)));

        // 选区跨行时，行首/行尾到换行符的部分也要高亮（宽度 = 1 个字符位）
        for line in &prepaint.lines {
            let idx = line.line;
            let y = bounds.origin.y + px(idx as f32 * line_height - scroll_y);
            if y + px(line_height) < bounds.origin.y || y > bounds.origin.y + bounds.size.height {
                continue;
            }
            let (ls, le) = {
                let e = self.editor.read(cx);
                (e.doc.line_start(idx), e.doc.line_end(idx))
            };
            let text_x = bounds.origin.x + gutter_w;

            // 当前行高亮
            if focused && idx == head_line {
                let mut current: Hsla = rgba(theme.selection).into();
                current.a *= 0.3;
                window.paint_quad(fill(
                    Bounds::new(
                        point(bounds.origin.x, y),
                        gpui::size(bounds.size.width, px(line_height)),
                    ),
                    current,
                ));
            }

            // 行号
            if show_line_numbers {
                line.number
                    .paint(
                        point(bounds.origin.x + px(12.), y),
                        px(line_height),
                        window,
                        cx,
                    )
                    .ok();
            }

            // 查找匹配高亮：全部匹配淡色，当前匹配亮色
            if search.open {
                for (index, m) in search.matches.iter().enumerate() {
                    if m.end <= ls || m.start >= le {
                        continue;
                    }
                    let ms = m.start.max(ls);
                    let me = m.end.min(le);
                    if me <= ms {
                        continue;
                    }
                    let x0 = line.shaped.x_for_index(ms - ls);
                    let x1 = line.shaped.x_for_index(me - ls);
                    let (bg, fg) = if index == search.current {
                        (theme.blue, theme.bg)
                    } else {
                        (theme.muted, theme.fg)
                    };
                    let mut quad = fill(
                        Bounds::new(
                            point(text_x + x0, y + px(line_height * 0.15)),
                            gpui::size((x1 - x0).max(px(2.)), px(line_height * 0.7)),
                        ),
                        rgb(bg),
                    );
                    quad.corner_radii = px(2.).into();
                    window.paint_quad(quad);
                    let _ = fg;
                }
            }

            // 选区
            if sel.end > sel.start {
                let is = sel.start.max(ls).min(le);
                let ie = sel.end.min(le).max(is);
                if ie > is {
                    let x0 = line.shaped.x_for_index(is - ls);
                    let x1 = line.shaped.x_for_index(ie - ls);
                    let mut w = x1 - x0;
                    // 选区延伸到行尾之外（跨行）：把换行符位置也算进去
                    if sel.end > le && idx + 1 < usize::MAX {
                        w += px(line_height * 0.5);
                    }
                    window.paint_quad(fill(
                        Bounds::new(
                            point(text_x + x0, y),
                            gpui::size(w.max(px(1.)), px(line_height)),
                        ),
                        rgba(theme.selection),
                    ));
                }
            }

            // 行文本
            line.shaped
                .paint(point(text_x, y), px(line_height), window, cx)
                .ok();

            // 光标
            if focused && sel.is_empty() && idx == head_line {
                let cursor_x = line.shaped.x_for_index(head - ls);
                window.paint_quad(fill(
                    Bounds::new(
                        point(text_x + cursor_x, y),
                        gpui::size(px(2.), px(line_height)),
                    ),
                    rgb(theme.blue),
                ));
            }

            // IME 组词下划线
            if let Some(marked) = &marked {
                paint_marked(
                    window,
                    marked,
                    ls,
                    le,
                    &line.shaped,
                    text_x,
                    y,
                    line_height,
                    theme.blue,
                );
            }
        }
    }
}

/// 组词范围在行内的部分画下划线。
#[allow(clippy::too_many_arguments)]
fn paint_marked(
    window: &mut Window,
    marked: &Range<usize>,
    ls: usize,
    le: usize,
    shaped: &ShapedLine,
    text_x: Pixels,
    y: Pixels,
    line_height: f32,
    color: u32,
) {
    let ms = marked.start.max(ls).min(le);
    let me = marked.end.min(le).max(ms);
    if me <= ms {
        return;
    }
    let x0 = shaped.x_for_index(ms - ls);
    let x1 = shaped.x_for_index(me - ls).max(x0);
    window.paint_quad(fill(
        Bounds::new(
            point(text_x + x0, y + px(line_height - 2.)),
            gpui::size((x1 - x0).max(px(1.)), px(2.)),
        ),
        rgb(color),
    ));
}

/// 样式片段 → gpui TextRun（总长 == 文本字节长）。
fn spans_to_runs(
    spans: &[(super::highlight::Span, usize)],
    mono: &gpui::Font,
    fg: u32,
) -> Vec<TextRun> {
    let mut runs = Vec::with_capacity(spans.len());
    for (span, len) in spans {
        if *len == 0 {
            continue;
        }
        let mut font = mono.clone();
        if span.bold {
            font.weight = gpui::FontWeight(700.);
        }
        if span.italic {
            font.style = gpui::FontStyle::Italic;
        }
        runs.push(TextRun {
            len: *len,
            font,
            color: rgb(span.color).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    if runs.is_empty() {
        // 空行 / 纯回退：给一个 0 长占位，避免 shape_line 对空 runs 的断言
        runs.push(TextRun {
            len: 0,
            font: mono.clone(),
            color: rgb(fg).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    runs
}
