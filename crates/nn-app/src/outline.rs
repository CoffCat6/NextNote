//! 大纲面板：把当前文档的符号 / 缩进层级列成一棵可点击跳转的树。
//!
//! 数据来自 `nn_core::outline`（纯逻辑，已 headless 测试）。这里只做两件事：
//! 1. 按活动标签惰性重算（文档 `edit_epoch` 变了才重算，避免每帧跑一遍）；
//! 2. 渲染成带层级缩进的列表，点击把光标跳到对应行。

use gpui::{CursorStyle, MouseButton, MouseDownEvent, prelude::*, px, rgb};

use nn_core::{OutlineItem, SymbolKind};

use crate::Root;

/// 大纲缓存：记住「这份文档的哪一版」算过，避免每帧重算。
#[derive(Debug, Default)]
pub(super) struct OutlineState {
    /// 上次计算对应的标签 id（换标签要重算）。
    tab_id: Option<u64>,
    /// 上次计算对应的文档修订号。
    epoch: u64,
    /// 缓存结果。
    items: Vec<OutlineItem>,
}

impl OutlineState {
    /// 按需重算：标签或文档修订号变化时才跑 `nn_core::outline`。
    pub(super) fn refresh(
        &mut self,
        tab_id: Option<u64>,
        epoch: u64,
        text: &str,
        language_id: &str,
        tab_width: usize,
    ) -> bool {
        if self.tab_id == tab_id && self.epoch == epoch {
            return false;
        }
        self.tab_id = tab_id;
        self.epoch = epoch;
        self.items = nn_core::outline(text, language_id, tab_width, nn_core::MAX_ITEMS);
        true
    }

    pub(super) fn items(&self) -> &[OutlineItem] {
        &self.items
    }
}

/// 渲染大纲列表。
pub(super) fn render(root: &mut Root, cx: &mut gpui::Context<Root>) -> gpui::Div {
    let theme = root.theme;
    let width = root.sidebar.width();
    let items = root.outline.items().to_vec();
    let scroll = root.outline_scroll.clone();

    let mut list = gpui::div()
        .id("outline-list")
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .track_scroll(&scroll);

    if items.is_empty() {
        list = list.child(
            gpui::div()
                .px_3()
                .py_2()
                .text_size(px(11.))
                .text_color(rgb(theme.muted))
                .child("当前文档没有可提取的大纲条目"),
        );
    }

    for (index, item) in items.iter().enumerate() {
        let line = item.line;
        let kind = item.kind;
        // 层级缩进：每级 10px，上限 8 级防止深层嵌套把文字挤出视野
        let indent = 6.0 + (item.depth.min(8) as f32) * 10.0;
        list = list.child(
            gpui::div()
                .id(("outline-row", index))
                .flex()
                .items_center()
                .gap_1()
                .h(px(20.))
                .pl(px(indent))
                .pr_2()
                .text_size(px(11.))
                .cursor(CursorStyle::PointingHand)
                .hover(|style| style.bg(rgb(theme.body_bg)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                        root.jump_to_outline_line(line, window, cx);
                    }),
                )
                .child(
                    gpui::div()
                        .flex_none()
                        .w(px(10.))
                        .text_color(rgb(kind_color(theme, kind)))
                        .child(kind.marker()),
                )
                .child(
                    gpui::div()
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_color(rgb(theme.fg))
                        .child(item.label.clone()),
                ),
        );
    }

    // 与文件树 header 同款的分区切换按钮：在大纲里也能一键切回文件树。
    let header = gpui::div()
        .flex()
        .items_center()
        .gap_1()
        .h(px(30.))
        .px_2()
        .border_b_1()
        .border_color(rgb(theme.overlay))
        .child(crate::sidebar::pane_tab(
            theme,
            "outline-pane-files",
            "文件",
            false,
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.set_sidebar_pane(crate::SidebarPane::Files, cx);
            }),
        ))
        .child(crate::sidebar::pane_tab(
            theme,
            "outline-pane-outline",
            "大纲",
            true,
            cx.listener(|_, _: &MouseDownEvent, _, _| {}),
        ))
        .child(gpui::div().w(px(6.)))
        .child(
            gpui::div()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(11.))
                .text_color(rgb(theme.muted))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(format!("{} 项", items.len())),
        );

    gpui::div()
        .flex()
        .flex_col()
        .w(px(width))
        .h_full()
        .flex_none()
        .bg(rgb(theme.surface))
        .child(header)
        .child(list)
}

/// 类别 → 标记颜色（函数用强调色，类型用绿色，其余弱化）。
fn kind_color(theme: nn_ui::Theme, kind: SymbolKind) -> u32 {
    match kind {
        SymbolKind::Function => theme.blue,
        SymbolKind::Class
        | SymbolKind::Struct
        | SymbolKind::Enum
        | SymbolKind::Trait
        | SymbolKind::Interface => theme.green,
        SymbolKind::Block | SymbolKind::Impl | SymbolKind::Module | SymbolKind::Section => {
            theme.muted
        }
    }
}
