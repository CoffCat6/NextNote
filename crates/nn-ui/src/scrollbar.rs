//! 可复用的桌面级悬浮滚动条组件（支持垂直/水平、滚轮同步、轨道点击跳转与拇指拖拽）。

use std::cell::Cell;
use std::rc::Rc;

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

/// 跨帧持久化的滚动条拖拽状态（轻量 `Rc<Cell>`，避免向各视图侵入额外事件处理）。
#[derive(Clone, Default)]
pub struct ScrollbarState {
    drag_grab_offset: Rc<Cell<Option<f32>>>,
}

impl ScrollbarState {
    pub fn new() -> Self {
        Self::default()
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

/// 绑定到 `ScrollHandle` 的轻量自绘滚动条元素，需置于对应滚动容器的同级覆盖位置。
pub struct Scrollbar {
    axis: ScrollbarAxis,
    handle: ScrollHandle,
    state: ScrollbarState,
    thumb_rest: gpui::Hsla,
    thumb_hover: gpui::Hsla,
    thumb_active: gpui::Hsla,
    thumb_border: gpui::Hsla,
    track_rest: gpui::Hsla,
    track_hover: gpui::Hsla,
}

impl Scrollbar {
    pub fn vertical(handle: ScrollHandle, state: ScrollbarState, theme: &Theme) -> Self {
        Self::new(ScrollbarAxis::Vertical, handle, state, theme)
    }

    pub fn horizontal(handle: ScrollHandle, state: ScrollbarState, theme: &Theme) -> Self {
        Self::new(ScrollbarAxis::Horizontal, handle, state, theme)
    }

    fn new(
        axis: ScrollbarAxis,
        handle: ScrollHandle,
        state: ScrollbarState,
        theme: &Theme,
    ) -> Self {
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
            handle,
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
        let max_offset = self.handle.max_offset();
        let offset = self.handle.offset();
        let pad = 4.0;
        let (track_len, max_scroll, scroll_pos, min_thumb) = match self.axis {
            ScrollbarAxis::Vertical => (
                (f32::from(bounds.size.height) - pad * 2.0).max(0.0),
                f32::from(max_offset.height),
                (-f32::from(offset.y)).max(0.0),
                32.0,
            ),
            ScrollbarAxis::Horizontal => (
                (f32::from(bounds.size.width) - pad * 2.0).max(0.0),
                f32::from(max_offset.width),
                (-f32::from(offset.x)).max(0.0),
                28.0,
            ),
        };
        let (thumb_pos, thumb_len) =
            compute_thumb_metrics(track_len, max_scroll, scroll_pos, min_thumb)?;
        Some((pad, track_len, max_scroll, thumb_pos, thumb_len))
    }

    fn apply_scroll_pos(handle: &ScrollHandle, axis: ScrollbarAxis, new_pos: f32) {
        let cur = handle.offset();
        match axis {
            ScrollbarAxis::Vertical => handle.set_offset(point(cur.x, px(-new_pos))),
            ScrollbarAxis::Horizontal => handle.set_offset(point(px(-new_pos), cur.y)),
        }
    }
}

impl gpui::IntoElement for Scrollbar {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for Scrollbar {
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
                style.inset.right = px(0.).into();
                style.size.width = px(12.).into();
            }
            ScrollbarAxis::Horizontal => {
                style.inset.left = px(0.).into();
                style.inset.right = px(0.).into();
                style.inset.bottom = px(0.).into();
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
        let max_offset = self.handle.max_offset();
        let max_scroll = match self.axis {
            ScrollbarAxis::Vertical => f32::from(max_offset.height),
            ScrollbarAxis::Horizontal => f32::from(max_offset.width),
        };
        if max_scroll <= 1.0 && self.state.drag_grab_offset.get().is_none() {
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
        let Some((pad, track_len, max_scroll, thumb_pos, thumb_len)) = self.axis_metrics(bounds)
        else {
            return;
        };
        let is_dragging = self.state.drag_grab_offset.get().is_some();
        let is_hovered = prepaint.as_ref().is_some_and(|h| h.is_hovered(window));
        let active_visual = is_hovered || is_dragging;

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
        thumb_quad.corner_radii = 999.0.into();
        thumb_quad.border_widths = gpui::Edges::all(px(1.0));
        thumb_quad.border_color = if active_visual {
            thumb_color
        } else {
            self.thumb_border
        };
        window.paint_quad(thumb_quad);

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
        let handle_down = self.handle.clone();
        let drag_down = self.state.drag_grab_offset.clone();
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
                Self::apply_scroll_pos(&handle_down, axis, new_pos);
                centered
            };
            drag_down.set(Some(grab));
            cx.stop_propagation();
            window.refresh();
        });

        let handle_move = self.handle.clone();
        let drag_move = self.state.drag_grab_offset.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, _cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            if let Some(grab) = drag_move.get() {
                let rel = pointer_axis(event.position);
                let new_pos = scroll_pos_from_pointer(rel, grab, track_len, thumb_len, max_scroll);
                Self::apply_scroll_pos(&handle_move, axis, new_pos);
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
