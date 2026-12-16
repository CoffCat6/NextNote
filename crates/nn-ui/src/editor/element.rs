//! 编辑区渲染：虚拟化多视觉行绘制。
//!
//! 软换行关闭时每个逻辑行恰好一个视觉行；开启后行高不再恒定，由
//! `WrapLayout` 维护「每逻辑行几个视觉行 + 前缀和」，可见范围按视觉行
//! 计算，绘制仍以逻辑行为单位（`WrappedLine::paint` 一次画完该行的所有
//! 视觉行），选区 / 搜索 / 光标 / IME 下划线按视觉行切片。

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Bounds, ContentMask, Element, ElementId, ElementInputHandler, Entity, GlobalElementId,
    Hsla, InspectorElementId, LayoutId, Pixels, ShapedLine, Style, TextAlign, TextRun, Window,
    fill, point, prelude::*, px, relative, rgb, rgba,
};

use super::{CodeEditor, LineLayout};
use nn_engine::bracket_match::{bracket_highlight_range, indent_level};

pub(crate) struct PreparedLine {
    pub(crate) layout: Rc<LineLayout>,
    pub(crate) number: ShapedLine,
    /// gutter 折叠标记（v 已折叠 / > 可折叠）。
    pub(crate) marker: Option<ShapedLine>,
    /// 每个样式片段的结束字节（行内偏移）→ 颜色，用于悬挂缩进的自绘文本。
    pub(crate) color_runs: Vec<(usize, u32)>,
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
        // 撑满父容器（flex_1），高度即视口高度；内容按 scroll 虚拟化绘制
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
        let (
            line_count,
            line_height,
            font_size,
            font,
            theme,
            wrap_enabled,
            show_line_numbers,
            compact,
            tab_width,
            hanging_indent,
        ) = {
            let e = self.editor.read(cx);
            (
                e.doc.line_count(),
                e.line_height,
                e.font_size,
                e.editor_font(),
                e.theme,
                e.prefs.word_wrap,
                e.show_line_numbers,
                e.compact,
                e.prefs.tab_width,
                e.prefs.wrap_hanging_indent,
            )
        };

        // 横向滚动只在关闭软换行时生效：正文整体左移，gutter 固定。
        let scroll_x = if wrap_enabled {
            0.0
        } else {
            self.editor.read(cx).scroll.offset_x()
        };

        // gutter 宽度：按行号位数用等宽 "0" 的实测宽度
        let digits = format!("{}", line_count.max(1)).len();
        let mono = font.clone();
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
        let char_width = f32::from(zero.width).max(1.0);
        let gutter_w = if compact {
            px(0.)
        } else if show_line_numbers {
            // 左侧留出折叠标记（约 14px），随后才是行号
            zero.width * (digits.max(2) as f32) + px(32.)
        } else {
            // 行号关闭时仍留出折叠标记的位置
            px(18.)
        };

        let text_x = bounds.origin.x + gutter_w - px(scroll_x);
        let text_width = (f32::from(bounds.size.width - gutter_w)).max(1.0);
        let view_h = f32::from(bounds.size.height).max(line_height);

        // 软换行布局：宽度 / 文档修订 / 开关变化时重新测量（测量用常规字形，
        // 实际绘制用高亮字形；等宽字体下换行点一致，偏差由 fix_row_count 兜底）。
        let text_system = window.text_system().clone();
        let (total_rows, scroll_y, wrap_width) = {
            let mut total_rows = 0;
            let mut scroll = 0.0;
            let mut wrap_width = text_width;
            self.editor.update(cx, |editor, _| {
                editor.ensure_wrap_layout(wrap_enabled, text_width, char_width, &text_system);
                wrap_width = if wrap_enabled {
                    editor.wrap.width().max(1.0)
                } else {
                    text_width
                };
                // 会话恢复时先记下了逻辑行；布局就绪后再换算成视觉行偏移
                if let Some(line) = editor.pending_scroll_line.take() {
                    let row = editor.wrap.line_start_row(line);
                    editor.scroll.set_offset(row as f32 * editor.line_height);
                }
                total_rows = editor.wrap.total_rows(editor.doc.line_count());
                let max_scroll = (total_rows as f32 * editor.line_height - view_h).max(0.0);
                let clamped = editor.scroll.offset().min(max_scroll);
                editor.scroll.set_max(max_scroll);
                editor.scroll.set_offset(clamped);
                scroll = clamped;
            });
            (total_rows, scroll, wrap_width)
        };

        let first_row =
            ((scroll_y / line_height).floor().max(0.0) as u64).min(total_rows.saturating_sub(1));
        let visible_rows = ((view_h / line_height).ceil() as u64 + 1).max(1);
        let (first_line, _) = self.editor.read(cx).wrap.row_to_line(first_row, line_count);
        let (last_line, _) = self
            .editor
            .read(cx)
            .wrap
            .row_to_line(first_row + visible_rows, line_count);

        let mut lines = Vec::with_capacity(last_line - first_line + 1);
        let mut layouts: Vec<Rc<LineLayout>> = Vec::with_capacity(last_line - first_line + 1);
        // 可见行的最大文本宽度（用于横向滚动上限；关闭软换行时才有意义）。
        let mut content_width = 0.0f32;

        for line in first_line..=last_line {
            // 被折叠的正文行不绘制（起始行仍可见）
            if self.editor.read(cx).wrap.is_hidden(line) {
                continue;
            }
            // 高亮 + 文本（一次 update 内完成，避免重复借用）
            let (content, runs, color_runs, start, end) = self.editor.update(cx, |editor, _| {
                let start = editor.doc.line_start(line);
                let end = editor.doc.line_end(line);
                let content = editor.doc.text_slice(start..end);
                let spans = editor.hl.highlight(line, |l| {
                    editor
                        .doc
                        .text_slice(editor.doc.line_start(l)..editor.doc.line_end(l))
                });
                let runs = spans_to_runs(&spans, &mono, theme.fg);
                let mut color_runs = Vec::with_capacity(spans.len());
                let mut acc = 0usize;
                for (span, len) in &spans {
                    if *len == 0 {
                        continue;
                    }
                    acc += *len;
                    color_runs.push((acc, span.color));
                }
                (content, runs, color_runs, start, end)
            });

            // 悬挂缩进：续行右移占宽，和测量用同一 helper 收窄折行宽度，
            // 保证绘制行数与行高表（滚动 / 命中测试）一致。
            let line_indent = super::wrap::continuation_indent(
                hanging_indent,
                &content,
                tab_width,
                char_width,
                wrap_width,
            );
            let shaped_wrap_width = wrap_enabled.then_some(px((wrap_width - line_indent).max(1.0)));
            let wrapped = text_system
                .shape_text(
                    content.clone().into(),
                    font_px,
                    &runs,
                    shaped_wrap_width,
                    None,
                )
                .ok()
                .and_then(|wrapped| wrapped.first().cloned());
            let Some(wrapped) = wrapped else {
                continue;
            };
            // 关闭软换行时一条逻辑行只有一个视觉行，末位置 x 即整行宽度。
            if !wrap_enabled
                && let Some(end) = wrapped.position_for_index(wrapped.len(), px(line_height))
            {
                content_width = content_width.max(f32::from(end.x));
            }

            let rows = wrapped.wrap_boundaries().len() + 1;
            let top = {
                let mut top = px(0.);
                self.editor.update(cx, |editor, _| {
                    // 实际字形与测量字形略有差异时修正行高表（少见）
                    editor.wrap.fix_row_count(line, rows as u32);
                    let start_row = editor.wrap.line_start_row(line);
                    top = bounds.origin.y + px(start_row as f32 * line_height - scroll_y);
                });
                top
            };

            let bracket_depth_start = self.editor.read(cx).bracket_depth_at_line(line);
            let layout = Rc::new(LineLayout::new(
                line,
                start,
                end,
                content,
                point(text_x, top),
                wrapped,
                line_indent,
                bracket_depth_start,
            ));
            let number_text = format!("{:>width$}", line + 1, width = digits.max(2));
            let mut number_run = muted_run.clone();
            number_run[0].len = number_text.len();
            let number =
                window
                    .text_system()
                    .shape_line(number_text.into(), font_px, &number_run, None);
            let fold = {
                let e = self.editor.read(cx);
                (!e.compact)
                    .then(|| {
                        e.folds
                            .start_at(line)
                            .map(|range| (range.end, e.folds.is_folded(line)))
                    })
                    .flatten()
            };
            let marker = fold.map(|(_, folded)| {
                let glyph = if folded { "v" } else { ">" };
                let mut marker_run = muted_run.clone();
                marker_run[0].len = glyph.len();
                marker_run[0].color = rgb(if folded { theme.blue } else { theme.muted }).into();
                window
                    .text_system()
                    .shape_line(glyph.into(), font_px, &marker_run, None)
            });
            lines.push(PreparedLine {
                layout: layout.clone(),
                number,
                marker,
                color_runs,
            });
            layouts.push(layout);
        }

        self.editor.update(cx, |editor, _| {
            editor.element_bounds.set(Some(bounds));
            editor.gutter_width.set(f32::from(gutter_w));
            editor.char_width.set(char_width);
            // 横向滚动上限：正文宽度超出文本区（视口宽 - gutter）的部分。
            // 软换行时正文不横向溢出，上限与位置都归零。
            if wrap_enabled {
                editor.scroll.set_max_x(0.0);
                editor.scroll.set_offset_x(0.0);
            } else {
                let text_width = (f32::from(bounds.size.width) - f32::from(gutter_w)).max(1.0);
                let max_x = (content_width - text_width).max(0.0);
                editor.scroll.set_max_x(max_x);
                let clamped = editor.scroll.offset_x().min(max_x);
                editor.scroll.set_offset_x(clamped);
            }
            *editor.layout.borrow_mut() = Some(Rc::new(layouts));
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
        // 性能埋点：本次绘制耗时（NN_PERF 开启时在 Drop 记录）。
        let _perf = crate::perf::PaintTimer::new();
        let focus_handle = self.editor.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );

        let search = self.editor.read(cx).search.clone();
        let (
            focused,
            theme,
            line_height,
            show_line_numbers,
            head,
            sel,
            marked,
            tab_width,
            extra_cursors,
            show_whitespace,
            show_trailing_whitespace,
            show_ruler,
            ruler_column,
            char_width,
            show_current_line,
        ) = {
            let e = self.editor.read(cx);
            let head = e.sel.head.min(e.doc.len_bytes());
            (
                e.focus_handle.is_focused(window),
                e.theme,
                e.line_height,
                e.show_line_numbers,
                head,
                e.sel.range(),
                e.marked_range.clone(),
                e.prefs.tab_width,
                e.extra_cursors.clone(),
                e.prefs.show_whitespace,
                e.prefs.show_trailing_whitespace,
                e.prefs.show_ruler,
                e.prefs.ruler_column,
                e.char_width.get(),
                e.prefs.show_current_line,
            )
        };
        // 括号匹配：光标紧邻括号时高亮配对双方（选区存在时不显示）
        let bracket_range = (focused && sel.is_empty())
            .then(|| bracket_highlight_range(&self.editor.read(cx).doc, head))
            .flatten();

        window.paint_quad(fill(bounds, rgb(theme.body_bg)));

        // 横向滚动：正文整体左移，行号 gutter 固定不动。
        // 正文绘制裁剪到文本区，避免滚动后的文字盖住行号。
        let scroll_x = self.editor.read(cx).scroll.offset_x();
        let gutter_w = self.editor.read(cx).gutter_width.get();
        let text_left = bounds.origin.x + px(gutter_w);
        let text_area = Bounds::new(
            point(text_left, bounds.origin.y),
            gpui::size(
                px((f32::from(bounds.size.width) - gutter_w).max(1.0)),
                bounds.size.height,
            ),
        );

        // 第一遍：gutter 固定元素（当前行高亮、行号、折叠标记、书签圆点）。
        for line in &prepaint.lines {
            let layout = &line.layout;
            let top = layout.origin.y;
            let rows = layout.row_count();
            let total_height = px(rows as f32 * line_height);
            if top + total_height < bounds.origin.y || top > bounds.origin.y + bounds.size.height {
                continue;
            }

            // 当前行高亮：整行淡染，便于快速定位光标所在行。
            // 选区存在时仍绘制（VS Code 行为），但只在获得焦点时显示。
            if focused && show_current_line && self.editor.read(cx).cursor_line() == layout.line {
                let mut band = fill(
                    Bounds::new(
                        point(bounds.origin.x, top),
                        gpui::size(bounds.size.width, total_height),
                    ),
                    rgba(theme.line_highlight),
                );
                band.corner_radii = px(0.).into();
                window.paint_quad(band);
            }

            // 行号只画在逻辑行第一个视觉行
            if show_line_numbers {
                line.number
                    .paint(
                        point(bounds.origin.x + px(16.), top),
                        px(line_height),
                        window,
                        cx,
                    )
                    .ok();
            }
            // 折叠标记画在 gutter 最左侧（行号之前）
            if let Some(marker) = &line.marker {
                marker
                    .paint(
                        point(bounds.origin.x + px(2.), top),
                        px(line_height),
                        window,
                        cx,
                    )
                    .ok();
            }
            // gutter diff 色条：右缘 3px 竖条（绿=新增 / 红=删除）。
            if let Some(kind) = self.editor.read(cx).line_diff.get(layout.line).copied() {
                let color = match kind {
                    1 => Some(theme.green),
                    2 => Some(theme.red),
                    _ => None,
                };
                if let Some(color) = color {
                    window.paint_quad(fill(
                        Bounds::new(
                            point(bounds.origin.x + px(gutter_w - 3.), top),
                            gpui::size(px(3.), total_height),
                        ),
                        rgb(color),
                    ));
                }
            }
            // 书签：gutter 左侧一个小圆点（仅逻辑行第一个视觉行）
            if self.editor.read(cx).bookmarks.contains(layout.line) {
                let dot = 5.0;
                let mut quad = fill(
                    Bounds::new(
                        point(
                            bounds.origin.x + px(2.),
                            top + px((line_height - dot) * 0.5),
                        ),
                        gpui::size(px(dot), px(dot)),
                    ),
                    rgb(theme.blue),
                );
                quad.corner_radii = px(dot * 0.5).into();
                window.paint_quad(quad);
            }
        }

        // 第二遍：正文与覆盖层，整体裁剪在文本区内并随横向滚动平移。
        window.with_content_mask(Some(ContentMask { bounds: text_area }), |window| {
            // 长行标尺：在指定字符列画一条贯穿视口的竖参考线（随正文平移）。
            if show_ruler && ruler_column > 0 {
                let ruler_x = text_left - px(scroll_x) + px(ruler_column as f32 * char_width);
                if ruler_x >= text_left && ruler_x < text_left + text_area.size.width {
                    window.paint_quad(fill(
                        Bounds::new(
                            point(ruler_x, bounds.origin.y),
                            gpui::size(px(1.), bounds.size.height),
                        ),
                        rgb(theme.overlay),
                    ));
                }
            }

            for line in &prepaint.lines {
                let layout = &line.layout;
                let top = layout.origin.y;
                let text_x = layout.origin.x;
                let rows = layout.row_count();
                let line_height_px = px(line_height);
                let total_height = px(rows as f32 * line_height);
                if top + total_height < bounds.origin.y
                    || top > bounds.origin.y + bounds.size.height
                {
                    continue;
                }

                // 缩进参考线：前导空格的每个缩进级别画一条弱化竖线
                {
                    let content = self
                        .editor
                        .read(cx)
                        .doc
                        .text_slice(layout.start..layout.end);
                    let level = indent_level(&content, tab_width);
                    if level > 0 {
                        let char_w = f32::from(layout.x_for_offset(1, 0, line_height).max(px(0.)));
                        for depth in 0..level {
                            let x = text_x + px(char_w * ((depth + 1) as f32) * tab_width as f32);
                            if f32::from(x) > f32::from(bounds.origin.x + bounds.size.width) {
                                break;
                            }
                            let mut guide = fill(
                                Bounds::new(point(x, top), gpui::size(px(1.), total_height)),
                                rgb(theme.overlay),
                            );
                            guide.corner_radii = px(0.).into();
                            window.paint_quad(guide);
                        }
                    }
                }

                // 括号匹配高亮（配对双方各一个方框）
                if let Some(range) = &bracket_range {
                    for offset in [range.start, range.end.saturating_sub(1)] {
                        if offset < layout.start || offset >= layout.end {
                            continue;
                        }
                        let local = offset - layout.start;
                        let row = layout.row_for_offset(local);
                        let x0 = layout.x_for_offset(local, row, line_height);
                        let char_w = layout
                            .x_for_offset(local + 1, row, line_height)
                            .max(x0 + px(line_height * 0.5))
                            - x0;
                        let y = top + px(row as f32 * line_height);
                        let mut quad = fill(
                            Bounds::new(
                                point(text_x + x0, y + px(1.)),
                                gpui::size(char_w.max(px(2.)), px(line_height - 2.)),
                            ),
                            rgba(theme.mark_bg),
                        );
                        quad.corner_radii = px(2.).into();
                        window.paint_quad(quad);
                    }
                }

                // 查找匹配：全部匹配淡色，当前匹配亮色；跨视觉行时按行切片
                if search.open && !search.matches.is_empty() {
                    // matches 升序且不重叠：跳过落在本行之前的匹配、越过本行即停，
                    // 避免每帧对每个可见行都扫描全部匹配（大文件百万级匹配时是关键优化）。
                    let first = search.matches.partition_point(|m| m.end <= layout.start);
                    for (index, m) in search.matches.iter().enumerate().skip(first) {
                        if m.start >= layout.end {
                            break;
                        }
                        let seg_start = m.start.max(layout.start);
                        let seg_end = m.end.min(layout.end);
                        if seg_end <= seg_start {
                            continue;
                        }
                        // 高亮统一走半透明 token（与主题强调色协调，不覆盖语法着色）。
                        let bg = if index == search.current {
                            theme.search_match_active
                        } else {
                            theme.search_match
                        };
                        for (row, range) in layout.rows.iter().enumerate() {
                            let a = seg_start.max(layout.start + range.start);
                            let b = seg_end.min(layout.start + range.end);
                            if b <= a {
                                continue;
                            }
                            let x0 = layout.x_for_offset(a - layout.start, row, line_height);
                            let x1 = layout.x_for_offset(b - layout.start, row, line_height);
                            let y = top + px(row as f32 * line_height);
                            let mut quad = fill(
                                Bounds::new(
                                    point(text_x + x0, y + px(line_height * 0.15)),
                                    gpui::size((x1 - x0).max(px(2.)), px(line_height * 0.7)),
                                ),
                                rgba(bg),
                            );
                            quad.corner_radii = px(2.).into();
                            window.paint_quad(quad);
                        }
                    }
                }

                // 选区：按视觉行切片；跨行选区在行尾额外补半格宽
                // 附加光标的选区（主选区随后统一画）
                for extra in &extra_cursors {
                    let sel = extra.range();
                    if sel.end <= sel.start {
                        continue;
                    }
                    let is = sel.start.max(layout.start);
                    let ie = sel.end.min(layout.end);
                    if ie > is {
                        for (row, range) in layout.rows.iter().enumerate() {
                            let a = is.max(layout.start + range.start);
                            let b = ie.min(layout.start + range.end);
                            if b <= a {
                                continue;
                            }
                            let x0 = layout.x_for_offset(a - layout.start, row, line_height);
                            let x1 = layout.x_for_offset(b - layout.start, row, line_height);
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(text_x + x0, top + px(row as f32 * line_height)),
                                    gpui::size((x1 - x0).max(px(1.)), line_height_px),
                                ),
                                rgba(theme.selection),
                            ));
                        }
                    }
                }
                if sel.end > sel.start {
                    let is = sel.start.max(layout.start);
                    let ie = sel.end.min(layout.end);
                    if ie > is {
                        for (row, range) in layout.rows.iter().enumerate() {
                            let a = is.max(layout.start + range.start);
                            let b = ie.min(layout.start + range.end);
                            if b <= a {
                                continue;
                            }
                            let x0 = layout.x_for_offset(a - layout.start, row, line_height);
                            let x1 = layout.x_for_offset(b - layout.start, row, line_height);
                            let mut w = x1 - x0;
                            // 选区延伸到行尾之外（跨逻辑行）：把换行符位置也算进去
                            let last_row = row + 1 == layout.row_count();
                            if last_row && sel.end > layout.end {
                                w += px(line_height * 0.5);
                            }
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(text_x + x0, top + px(row as f32 * line_height)),
                                    gpui::size(w.max(px(1.)), line_height_px),
                                ),
                                rgba(theme.selection),
                            ));
                        }
                    }
                }

                // 空白字符点 / Tab 箭头（在文字之下绘制，正好落在空格位）
                if show_whitespace {
                    paint_whitespace_marks(window, layout, text_x, top, line_height, theme.muted);
                }
                // 行尾空白标记：行末空白覆盖一层很淡的底色（红色低透明度，不刺眼）
                if show_trailing_whitespace {
                    paint_trailing_whitespace(
                        window,
                        layout,
                        text_x,
                        top,
                        line_height,
                        (theme.red << 8) | 0x26,
                    );
                }

                // 行文本：悬挂缩进的多视觉行用自绘（续行右移），其余走 WrappedLine::paint
                if layout.rows.len() > 1 && layout.continuation_indent > 0.0 {
                    paint_indented_text(window, layout, &line.color_runs, line_height);
                } else {
                    layout
                        .wrapped
                        .paint(
                            layout.origin,
                            line_height_px,
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        )
                        .ok();
                }

                // 光标（主光标 + 附加光标）：聚焦且处于闪烁可见相位时绘制。
                if focused && self.editor.read(cx).cursor_blink_on.get() {
                    let doc_line = self.editor.read(cx).doc.line_of(head);
                    if sel.is_empty() && layout.line == doc_line {
                        let local = head - layout.start;
                        let row = layout.row_for_offset(local);
                        let cursor_x = layout.x_for_offset(local, row, line_height);
                        window.paint_quad(fill(
                            Bounds::new(
                                point(text_x + cursor_x, top + px(row as f32 * line_height)),
                                gpui::size(px(2.), line_height_px),
                            ),
                            rgb(theme.blue),
                        ));
                    }
                    for extra in &extra_cursors {
                        if extra.is_empty()
                            && extra.head >= layout.start
                            && extra.head <= layout.end
                        {
                            let local = extra.head - layout.start;
                            let row = layout.row_for_offset(local);
                            let cursor_x = layout.x_for_offset(local, row, line_height);
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(text_x + cursor_x, top + px(row as f32 * line_height)),
                                    gpui::size(px(2.), line_height_px),
                                ),
                                rgb(theme.blue),
                            ));
                        }
                    }
                }

                // IME 组词下划线（按视觉行切片）
                if let Some(marked) = &marked {
                    paint_marked(window, marked, layout, text_x, top, line_height, theme.blue);
                }
            }
        });
    }
}

/// 组词范围在逻辑行上的部分按视觉行画下划线。
fn paint_marked(
    window: &mut Window,
    marked: &Range<usize>,
    layout: &LineLayout,
    text_x: Pixels,
    top: Pixels,
    line_height: f32,
    color: u32,
) {
    let a = marked.start.max(layout.start);
    let b = marked.end.min(layout.end);
    if b <= a {
        return;
    }
    let start = a - layout.start;
    let end = b - layout.start;
    for (row, range) in layout.rows.iter().enumerate() {
        let from = start.max(range.start);
        let to = end.min(range.end);
        if to <= from {
            continue;
        }
        let x0 = layout.x_for_offset(from, row, line_height);
        let x1 = layout.x_for_offset(to, row, line_height).max(x0);
        let y = top + px(row as f32 * line_height) + px(line_height - 2.);
        window.paint_quad(fill(
            Bounds::new(
                point(text_x + x0, y),
                gpui::size((x1 - x0).max(px(1.)), px(2.)),
            ),
            rgb(color),
        ));
    }
}

/// 视觉行右边界 x：`offset` 到达该行末尾时用 `row_width`（避免落到下一行行首）。
fn edge_x(
    layout: &LineLayout,
    offset: usize,
    row_end: usize,
    row: usize,
    line_height: f32,
) -> Pixels {
    if offset >= row_end {
        layout.row_width(row, line_height)
    } else {
        layout.x_for_offset(offset, row, line_height)
    }
}

/// 绘制空白字符：空格画小方点，Tab 画一条横线（长度即其视觉宽度）。
fn paint_whitespace_marks(
    window: &mut Window,
    layout: &LineLayout,
    text_x: Pixels,
    top: Pixels,
    line_height: f32,
    color: u32,
) {
    for (row, range) in layout.rows.iter().enumerate() {
        if range.start >= range.end {
            continue;
        }
        let row_top = top + px(row as f32 * line_height);
        let slice = &layout.text[range.clone()];
        let mut byte = range.start;
        for ch in slice.chars() {
            let w = ch.len_utf8();
            match ch {
                ' ' => {
                    let x0 = layout.x_for_offset(byte, row, line_height);
                    let x1 = edge_x(layout, byte + w, range.end, row, line_height);
                    let center = x0 + (x1 - x0) * 0.5;
                    let dot = px(2.);
                    window.paint_quad(fill(
                        Bounds::new(
                            point(
                                text_x + center - dot * 0.5,
                                row_top + px(line_height * 0.5) - dot * 0.5,
                            ),
                            gpui::size(dot, dot),
                        ),
                        rgb(color),
                    ));
                }
                '\t' => {
                    let x0 = layout.x_for_offset(byte, row, line_height);
                    let x1 = edge_x(layout, byte + w, range.end, row, line_height);
                    let y = row_top + px(line_height * 0.5);
                    window.paint_quad(fill(
                        Bounds::new(
                            point(text_x + x0 + px(1.), y),
                            gpui::size((x1 - x0 - px(2.)).max(px(1.)), px(1.)),
                        ),
                        rgb(color),
                    ));
                }
                _ => {}
            }
            byte += w;
        }
    }
}

/// 行尾空白标记：行末连续空格 / Tab 覆盖一层很淡的背景色（不做醒目红线）。
fn paint_trailing_whitespace(
    window: &mut Window,
    layout: &LineLayout,
    text_x: Pixels,
    top: Pixels,
    line_height: f32,
    color: u32,
) {
    let text = &layout.text;
    let start_ws = text.trim_end_matches([' ', '\t']).len();
    if start_ws >= text.len() {
        return;
    }
    for (row, range) in layout.rows.iter().enumerate() {
        let a = start_ws.max(range.start);
        let b = text.len().min(range.end);
        if b <= a {
            continue;
        }
        let x0 = layout.x_for_offset(a, row, line_height);
        let x1 = edge_x(layout, b, range.end, row, line_height);
        let y = top + px(row as f32 * line_height) + px(2.);
        let h = px((line_height - 4.).max(1.));
        window.paint_quad(fill(
            Bounds::new(point(text_x + x0, y), gpui::size((x1 - x0).max(px(1.)), h)),
            rgba(color),
        ));
    }
}

/// 悬挂缩进行的自绘文本：逐字形绘制，续行按 `continuation_indent` 右移。
///
/// 与 `WrappedLine::paint` 的区别仅在于换行后 x 起点额外加上续行缩进；
/// 颜色取自高亮片段（`color_runs`），字形 / 字体由 shape 结果直接复用。
/// 彩虹括号配色（6 色循环，深浅主题都有足够对比）。
const BRACKET_COLORS: [u32; 6] = [
    0xE5C07B, // 黄
    0xC678DD, // 紫
    0x61AFEF, // 蓝
    0x98C379, // 绿
    0xE06C75, // 红
    0x56B6C2, // 青
];

/// 为一行内的括号字符计算按嵌套深度着色的颜色映射（字节偏移 → 颜色）。
fn bracket_color_map(text: &str, start_depth: u32) -> std::collections::HashMap<usize, Hsla> {
    let mut map = std::collections::HashMap::new();
    let mut depth = start_depth;
    for (index, c) in text.char_indices() {
        match c {
            '(' | '[' | '{' => {
                map.insert(
                    index,
                    rgb(BRACKET_COLORS[(depth as usize) % BRACKET_COLORS.len()]).into(),
                );
                depth = depth.saturating_add(1);
            }
            ')' | ']' | '}' => {
                depth = depth.saturating_sub(1);
                map.insert(
                    index,
                    rgb(BRACKET_COLORS[(depth as usize) % BRACKET_COLORS.len()]).into(),
                );
            }
            _ => {}
        }
    }
    map
}

fn paint_indented_text(
    window: &mut Window,
    layout: &LineLayout,
    color_runs: &[(usize, u32)],
    line_height: f32,
) {
    let wrapped = &layout.wrapped;
    let font_size = wrapped.font_size();
    let ascent = f32::from(wrapped.ascent());
    let descent = f32::from(wrapped.descent());
    let padding_top = (line_height - ascent - descent) / 2.0;
    let boundaries = wrapped.wrap_boundaries();
    let text_x = layout.origin.x;
    let top = layout.origin.y;
    let mut row = 0usize;
    let mut row_start_x = px(0.);
    let resolve = |index: usize| -> Hsla {
        for (end, color) in color_runs {
            if index < *end {
                return rgb(*color).into();
            }
        }
        rgb(0xffffff).into()
    };
    let bracket_colors = bracket_color_map(&layout.text, layout.bracket_depth_start);
    for (run_ix, run) in wrapped.runs().iter().enumerate() {
        for (glyph_ix, glyph) in run.glyphs.iter().enumerate() {
            if boundaries
                .get(row)
                .is_some_and(|b| b.run_ix == run_ix && b.glyph_ix == glyph_ix)
            {
                row += 1;
                row_start_x = glyph.position.x;
            }
            let indent = if row > 0 {
                px(layout.continuation_indent)
            } else {
                px(0.)
            };
            let x = text_x + indent + (glyph.position.x - row_start_x);
            let y = top + px(row as f32 * line_height) + px(padding_top + ascent);
            let origin = point(x, y);
            let color = bracket_colors
                .get(&glyph.index)
                .copied()
                .unwrap_or_else(|| resolve(glyph.index));
            if glyph.is_emoji {
                let _ = window.paint_emoji(origin, run.font_id, glyph.id, font_size);
            } else {
                let _ = window.paint_glyph(origin, run.font_id, glyph.id, font_size, color);
            }
        }
    }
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
        // 空行 / 纯回退：给一个 0 长占位，避免 shape_text 对空 runs 的断言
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

#[cfg(test)]
mod tests {
    use super::spans_to_runs;
    use crate::editor::highlight::Span;
    use gpui::{FontStyle, FontWeight};

    fn span(color: u32, bold: bool, italic: bool) -> Span {
        Span {
            color,
            bold,
            italic,
        }
    }

    #[test]
    fn spans_to_runs_skips_zero_length_and_applies_styles() {
        let mono = gpui::font("Mono");
        // 空输入 → 单个 0 长占位 run（避免 shape_text 对空 runs 的断言）
        let empty = spans_to_runs(&[], &mono, 0xFFFFFF);
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].len, 0);

        let spans = vec![
            (span(0x112233, true, false), 3usize),  // 粗体
            (span(0x778899, false, false), 0usize), // 零长 → 跳过
            (span(0x445566, false, true), 2usize),  // 斜体
        ];
        let runs = spans_to_runs(&spans, &mono, 0xFFFFFF);
        assert_eq!(runs.len(), 2, "零长 span 应被跳过");
        assert_eq!(runs[0].len, 3);
        assert_eq!(runs[0].font.weight, FontWeight(700.));
        assert_eq!(runs[1].len, 2);
        assert_eq!(runs[1].font.style, FontStyle::Italic);
    }
}
