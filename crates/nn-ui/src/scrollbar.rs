//! 可复用的桌面级悬浮滚动条组件（支持垂直/水平、滚轮同步、轨道点击跳转与拇指拖拽）。

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    App, Bounds, DispatchPhase, Element, ElementId, GlobalElementId, Hitbox, HitboxBehavior,
    InspectorElementId, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, Position, ScrollHandle, Style, Window, fill, point, px, rgb, size,
};

use crate::theme::Theme;

/// 滚动条方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollbarAxis {
    Vertical,
    Horizontal,
}

/// 滚动位置模型：滚动条只负责展示与拖拽，读写位置交给具体实现。
///
/// 这样既能接 GPUI 的 [`ScrollHandle`]（nextmd 的滚动容器），也能接编辑器
/// 自己的滚动状态（[`ScrollState`]），不必两套滚动条。
pub trait ScrollModel: Clone + 'static {
    fn scroll_offset(&self, axis: ScrollbarAxis) -> f32;
    fn scroll_max(&self, axis: ScrollbarAxis) -> f32;
    fn scroll_to(&self, axis: ScrollbarAxis, value: f32);
}

impl ScrollModel for ScrollHandle {
    fn scroll_offset(&self, axis: ScrollbarAxis) -> f32 {
        let offset = self.offset();
        match axis {
            ScrollbarAxis::Vertical => (-f32::from(offset.y)).max(0.0),
            ScrollbarAxis::Horizontal => (-f32::from(offset.x)).max(0.0),
        }
    }

    fn scroll_max(&self, axis: ScrollbarAxis) -> f32 {
        let max = self.max_offset();
        match axis {
            ScrollbarAxis::Vertical => f32::from(max.height),
            ScrollbarAxis::Horizontal => f32::from(max.width),
        }
    }

    fn scroll_to(&self, axis: ScrollbarAxis, value: f32) {
        let cur = self.offset();
        match axis {
            ScrollbarAxis::Vertical => ScrollHandle::set_offset(self, point(cur.x, px(-value))),
            ScrollbarAxis::Horizontal => ScrollHandle::set_offset(self, point(px(-value), cur.y)),
        }
    }
}

/// 自绘滚动状态（编辑器用）：不依赖 GPUI 的 `ScrollHandle`，由渲染层每帧
/// 回写内容高度对应的上限，滚动条拖拽 / 滚轮 / 光标跟随共用同一份位置。
#[derive(Clone, Default)]
pub struct ScrollState {
    inner: Rc<ScrollStateInner>,
}

#[derive(Default)]
struct ScrollStateInner {
    offset: Cell<f32>,
    max: Cell<f32>,
    /// 横向滚动位置与上限（纵向滚动量在 `offset` / `max`）。
    offset_x: Cell<f32>,
    max_x: Cell<f32>,
}

impl ScrollState {
    /// 当前纵向滚动位置（px，>= 0）。
    pub fn offset(&self) -> f32 {
        self.inner.offset.get()
    }

    /// 当前纵向可滚动上限（px，>= 0），由渲染层按内容高度与视口写入。
    pub fn max(&self) -> f32 {
        self.inner.max.get()
    }

    pub fn set_offset(&self, value: f32) {
        self.inner.offset.set(value.max(0.0));
    }

    pub fn set_max(&self, value: f32) {
        self.inner.max.set(value.max(0.0));
    }

    /// 当前横向滚动位置（px，>= 0）。
    pub fn offset_x(&self) -> f32 {
        self.inner.offset_x.get()
    }

    /// 当前横向可滚动上限（px，>= 0），由渲染层按内容宽度与视口写入。
    pub fn max_x(&self) -> f32 {
        self.inner.max_x.get()
    }

    pub fn set_offset_x(&self, value: f32) {
        self.inner.offset_x.set(value.max(0.0));
    }

    pub fn set_max_x(&self, value: f32) {
        self.inner.max_x.set(value.max(0.0));
    }
}

impl ScrollModel for ScrollState {
    fn scroll_offset(&self, axis: ScrollbarAxis) -> f32 {
        match axis {
            ScrollbarAxis::Vertical => self.offset(),
            ScrollbarAxis::Horizontal => self.offset_x(),
        }
    }

    fn scroll_max(&self, axis: ScrollbarAxis) -> f32 {
        match axis {
            ScrollbarAxis::Vertical => self.max(),
            ScrollbarAxis::Horizontal => self.max_x(),
        }
    }

    fn scroll_to(&self, axis: ScrollbarAxis, value: f32) {
        // 拖拽时 `Scrollbar` 会 window.refresh()，这里只需钳到上限
        match axis {
            ScrollbarAxis::Vertical => {
                self.set_offset(value);
                self.inner.offset.set(self.offset().min(self.max()));
            }
            ScrollbarAxis::Horizontal => {
                self.set_offset_x(value);
                self.inner.offset_x.set(self.offset_x().min(self.max_x()));
            }
        }
    }
}

/// 滚动条闲置多久后自动隐藏（毫秒）。滚动 / 拖拽期间持续显示。
const SCROLLBAR_AUTOHIDE_IDLE_MS: f32 = 700.0;

/// 跨帧持久化的滚动条拖拽状态（轻量 `Rc<Cell>`，避免向各视图侵入额外事件处理）。
#[derive(Clone, Default)]
pub struct ScrollbarState {
    drag_grab_offset: Rc<Cell<Option<f32>>>,
    last_activity: Rc<Cell<Option<Instant>>>,
}

impl ScrollbarState {
    pub fn new() -> Self {
        Self::default()
    }

    /// 记录一次滚动活动（滚轮 / 拖拽 / 光标跟随），让滚动条显示并续期隐藏计时。
    pub fn note_activity(&self) {
        self.last_activity.set(Some(Instant::now()));
    }

    /// 滚动条是否应显示：刚发生过滚动活动，或正在拖拽中。
    pub fn is_active(&self) -> bool {
        if self.drag_grab_offset.get().is_some() {
            return true;
        }
        let Some(last) = self.last_activity.get() else {
            return false;
        };
        last.elapsed().as_secs_f32() * 1000.0 < SCROLLBAR_AUTOHIDE_IDLE_MS
    }
}

/// 根据视口尺寸、最大可滚距与当前位置计算滑块 `(偏移, 长度)`；无需滚动时返回 `None`。
pub fn compute_thumb_metrics(
    viewport: f32,
    max_scroll: f32,
    scroll_pos: f32,
    min_thumb: f32,
) -> Option<(f32, f32)> {
    if viewport <= 1.0 || max_scroll <= 1.0 {
        return None;
    }
    let content = viewport + max_scroll;
    let thumb_len = (viewport * (viewport / content)).clamp(min_thumb.min(viewport), viewport);
    let slack = (viewport - thumb_len).max(0.0);
    let ratio = (scroll_pos / max_scroll).clamp(0.0, 1.0);
    Some((ratio * slack, thumb_len))
}

/// 根据指针在轨道上的相对位置与抓手偏移反算目标滚动位置。
pub fn scroll_pos_from_pointer(
    pointer_rel: f32,
    grab_offset: f32,
    viewport: f32,
    thumb_len: f32,
    max_scroll: f32,
) -> f32 {
    let slack = (viewport - thumb_len).max(0.0);
    if slack <= 0.0 || max_scroll <= 0.0 {
        return 0.0;
    }
    let thumb_pos = (pointer_rel - grab_offset).clamp(0.0, slack);
    (thumb_pos / slack) * max_scroll
}

/// 绑定到 [`ScrollModel`] 的轻量自绘滚动条元素，需置于对应滚动容器的同级覆盖位置。
pub struct Scrollbar<M: ScrollModel = ScrollHandle> {
    axis: ScrollbarAxis,
    model: M,
    state: ScrollbarState,
    thumb_rest: gpui::Hsla,
    thumb_hover: gpui::Hsla,
    thumb_active: gpui::Hsla,
    thumb_border: gpui::Hsla,
    track_rest: gpui::Hsla,
    track_hover: gpui::Hsla,
}

impl<M: ScrollModel> Scrollbar<M> {
    pub fn vertical(model: M, state: ScrollbarState, theme: &Theme) -> Self {
        Self::new(ScrollbarAxis::Vertical, model, state, theme)
    }

    pub fn horizontal(model: M, state: ScrollbarState, theme: &Theme) -> Self {
        Self::new(ScrollbarAxis::Horizontal, model, state, theme)
    }

    fn new(axis: ScrollbarAxis, model: M, state: ScrollbarState, theme: &Theme) -> Self {
        let mut thumb_rest: gpui::Hsla = rgb(theme.muted).into();
        thumb_rest.a = 0.68;
        let mut thumb_hover: gpui::Hsla = rgb(theme.blue).into();
        thumb_hover.a = 0.80;
        let mut thumb_active: gpui::Hsla = rgb(theme.blue).into();
        thumb_active.a = 0.96;
        let mut thumb_border: gpui::Hsla = rgb(theme.fg).into();
        thumb_border.a = 0.22;
        let mut track_rest: gpui::Hsla = rgb(theme.overlay).into();
        track_rest.a = 0.18;
        let mut track_hover: gpui::Hsla = rgb(theme.overlay).into();
        track_hover.a = 0.45;
        Self {
            axis,
            model,
            state,
            thumb_rest,
            thumb_hover,
            thumb_active,
            thumb_border,
            track_rest,
            track_hover,
        }
    }

    fn axis_metrics(&self, bounds: Bounds<Pixels>) -> Option<(f32, f32, f32, f32, f32)> {
        let pad = 4.0;
        let (track_len, max_scroll, scroll_pos, min_thumb) = match self.axis {
            ScrollbarAxis::Vertical => (
                (f32::from(bounds.size.height) - pad * 2.0).max(0.0),
                self.model.scroll_max(ScrollbarAxis::Vertical),
                self.model.scroll_offset(ScrollbarAxis::Vertical),
                32.0,
            ),
            ScrollbarAxis::Horizontal => (
                (f32::from(bounds.size.width) - pad * 2.0).max(0.0),
                self.model.scroll_max(ScrollbarAxis::Horizontal),
                self.model.scroll_offset(ScrollbarAxis::Horizontal),
                28.0,
            ),
        };
        let (thumb_pos, thumb_len) =
            compute_thumb_metrics(track_len, max_scroll, scroll_pos, min_thumb)?;
        Some((pad, track_len, max_scroll, thumb_pos, thumb_len))
    }

    fn apply_scroll_pos(model: &M, axis: ScrollbarAxis, new_pos: f32) {
        model.scroll_to(axis, new_pos);
    }
}

impl<M: ScrollModel> gpui::IntoElement for Scrollbar<M> {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl<M: ScrollModel> Element for Scrollbar<M> {
    type RequestLayoutState = ();
    type PrepaintState = Option<Hitbox>;

    fn id(&self) -> Option<ElementId> {
        None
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
        let mut style = Style {
            position: Position::Absolute,
            ..Default::default()
        };
        match self.axis {
            ScrollbarAxis::Vertical => {
                style.inset.top = px(0.).into();
                style.inset.bottom = px(0.).into();
                // 与编辑区右侧留间隙，悬浮感更整洁。
                style.inset.right = px(4.).into();
                style.size.width = px(12.).into();
            }
            ScrollbarAxis::Horizontal => {
                style.inset.left = px(0.).into();
                style.inset.right = px(0.).into();
                // 与编辑区底部留间隙。
                style.inset.bottom = px(4.).into();
                style.size.height = px(8.).into();
            }
        }
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        let max_scroll = self.model.scroll_max(self.axis);
        // 命中区始终存在（内容溢出时），否则隐藏态无法拖拽 / 悬停唤出；
        // 绘制层按活动状态决定是否真的画出来。
        if max_scroll <= 1.0 {
            return None;
        }
        Some(window.insert_hitbox(bounds, HitboxBehavior::BlockMouseExceptScroll))
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        _cx: &mut App,
    ) {
        // 自动隐藏：没有滚动活动且未被悬停时不绘制，但命中区仍在（可唤出 / 拖拽）。
        let Some((pad, track_len, max_scroll, thumb_pos, thumb_len)) = self.axis_metrics(bounds)
        else {
            return;
        };
        let is_dragging = self.state.drag_grab_offset.get().is_some();
        let is_hovered = prepaint.as_ref().is_some_and(|h| h.is_hovered(window));
        let active_visual = is_hovered || is_dragging || self.state.is_active();
        // 自动隐藏：无滚动活动、未悬停、未拖拽时不绘制（命中区仍保留，可唤出 / 拖拽）。
        if active_visual {
            window.paint_quad(fill(
                bounds,
                if active_visual {
                    self.track_hover
                } else {
                    self.track_rest
                },
            ));

            let thumb_color = if is_dragging {
                self.thumb_active
            } else if is_hovered {
                self.thumb_hover
            } else {
                self.thumb_rest
            };

            let thumb_bounds = match self.axis {
                ScrollbarAxis::Vertical => {
                    let thickness = if active_visual { 8.0 } else { 6.5 };
                    let x = f32::from(bounds.right()) - thickness - 2.0;
                    let y = f32::from(bounds.top()) + pad + thumb_pos;
                    Bounds::new(point(px(x), px(y)), size(px(thickness), px(thumb_len)))
                }
                ScrollbarAxis::Horizontal => {
                    let thickness = if active_visual { 5.5 } else { 4.5 };
                    let x = f32::from(bounds.left()) + pad + thumb_pos;
                    let y = f32::from(bounds.bottom()) - thickness - 1.5;
                    Bounds::new(point(px(x), px(y)), size(px(thumb_len), px(thickness)))
                }
            };
            let mut thumb_quad = fill(thumb_bounds, thumb_color);
            // 圆角取短边一半：999px 的半径在 gpui 0.2.2 的 SDF 里会退化，整个滑块画不出来
            let radius = match self.axis {
                ScrollbarAxis::Vertical => f32::from(thumb_bounds.size.width) * 0.5,
                ScrollbarAxis::Horizontal => f32::from(thumb_bounds.size.height) * 0.5,
            };
            thumb_quad.corner_radii = px(radius).into();
            thumb_quad.border_widths = gpui::Edges::all(px(1.0));
            thumb_quad.border_color = if active_visual {
                thumb_color
            } else {
                self.thumb_border
            };
            window.paint_quad(thumb_quad);
        }

        let axis = self.axis;
        let origin_axis = match axis {
            ScrollbarAxis::Vertical => f32::from(bounds.top()) + pad,
            ScrollbarAxis::Horizontal => f32::from(bounds.left()) + pad,
        };
        let pointer_axis = move |pos: Point<Pixels>| -> f32 {
            match axis {
                ScrollbarAxis::Vertical => f32::from(pos.y) - origin_axis,
                ScrollbarAxis::Horizontal => f32::from(pos.x) - origin_axis,
            }
        };

        let hitbox = prepaint.clone();
        let model_down = self.model.clone();
        let drag_down = self.state.drag_grab_offset.clone();
        let state_down = self.state.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble
                || event.button != MouseButton::Left
                || !hitbox.as_ref().is_some_and(|h| h.is_hovered(window))
            {
                return;
            }
            let rel = pointer_axis(event.position);
            let grab = if rel >= thumb_pos && rel <= thumb_pos + thumb_len {
                rel - thumb_pos
            } else {
                let centered = thumb_len * 0.5;
                let new_pos =
                    scroll_pos_from_pointer(rel, centered, track_len, thumb_len, max_scroll);
                Self::apply_scroll_pos(&model_down, axis, new_pos);
                centered
            };
            drag_down.set(Some(grab));
            state_down.note_activity();
            cx.stop_propagation();
            window.refresh();
        });

        let model_move = self.model.clone();
        let drag_move = self.state.drag_grab_offset.clone();
        let state_move = self.state.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            if let Some(grab) = drag_move.get() {
                let rel = pointer_axis(event.position);
                let new_pos = scroll_pos_from_pointer(rel, grab, track_len, thumb_len, max_scroll);
                Self::apply_scroll_pos(&model_move, axis, new_pos);
                state_move.note_activity();
                window.refresh();
            }
        });

        let drag_up = self.state.drag_grab_offset.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, _cx| {
            if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                return;
            }
            if drag_up.get().is_some() {
                drag_up.set(None);
                window.refresh();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumb_metrics_hide_when_not_overflowing_and_clamp_min() {
        assert_eq!(compute_thumb_metrics(400.0, 0.0, 0.0, 28.0), None);
        assert_eq!(compute_thumb_metrics(400.0, 0.5, 0.0, 28.0), None);

        // 长文档滑块受最小长度保护，不至于缩成不可拖动的像素点
        let (pos, len) = compute_thumb_metrics(400.0, 10000.0, 5000.0, 28.0).unwrap();
        assert!((len - 28.0).abs() < 1e-4);
        assert!((pos - (400.0 - 28.0) * 0.5).abs() < 1e-4);
    }

    #[test]
    fn scroll_state_clamps_drag_to_known_max() {
        let state = ScrollState::default();
        state.set_max(100.0);
        state.scroll_to(ScrollbarAxis::Vertical, 150.0);
        assert_eq!(state.offset(), 100.0, "拖拽不能超过已知上限");
        state.scroll_to(ScrollbarAxis::Vertical, -20.0);
        assert_eq!(state.offset(), 0.0);
        state.set_offset(-5.0);
        assert_eq!(state.offset(), 0.0, "负偏移归零");
        // 上限未知（首帧前）时钳到 0，避免滚动条把内容推到空白
        state.set_max(0.0);
        state.scroll_to(ScrollbarAxis::Vertical, 80.0);
        assert_eq!(state.offset(), 0.0);
    }

    #[test]
    fn scrollbar_hides_when_idle_and_shows_on_activity() {
        let state = ScrollbarState::new();
        assert!(!state.is_active(), "没有滚动活动时滚动条应隐藏（自动隐藏）");
        state.note_activity();
        assert!(state.is_active(), "刚滚动过应显示");
    }

    #[test]
    fn scroll_state_keeps_axes_independent() {
        let state = ScrollState::default();
        state.set_max(100.0);
        state.set_max_x(400.0);
        state.scroll_to(ScrollbarAxis::Vertical, 80.0);
        state.scroll_to(ScrollbarAxis::Horizontal, 250.0);
        assert_eq!(state.offset(), 80.0, "横向滚动不应影响纵向位置");
        assert_eq!(state.offset_x(), 250.0);
        // 两个方向各自钳到自己的上限
        state.scroll_to(ScrollbarAxis::Vertical, 999.0);
        state.scroll_to(ScrollbarAxis::Horizontal, 999.0);
        assert_eq!(state.offset(), 100.0);
        assert_eq!(state.offset_x(), 400.0);
        state.set_offset_x(-20.0);
        assert_eq!(state.offset_x(), 0.0, "负横向偏移归零");
    }

    #[test]
    fn pointer_drag_roundtrips_scroll_offset() {
        let viewport = 500.0;
        let max_scroll = 1500.0;
        let (_, thumb_len) = compute_thumb_metrics(viewport, max_scroll, 0.0, 28.0).unwrap();
        let slack = viewport - thumb_len;
        let pos_mid =
            scroll_pos_from_pointer(slack * 0.5 + 10.0, 10.0, viewport, thumb_len, max_scroll);
        assert!((pos_mid - max_scroll * 0.5).abs() < 1e-3);
        // 超出两端边界应稳健钳位
        assert_eq!(
            scroll_pos_from_pointer(-100.0, 0.0, viewport, thumb_len, max_scroll),
            0.0
        );
        assert_eq!(
            scroll_pos_from_pointer(9999.0, 0.0, viewport, thumb_len, max_scroll),
            max_scroll
        );
    }
}
