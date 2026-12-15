//! 大纲面板：把当前文档的符号 / 缩进层级列成一棵可点击跳转、可折叠的树。
//!
//! 数据来自 `nn_core::outline`（纯逻辑，已 headless 测试）。这里负责：
//! 1. 按活动标签惰性重算（文档 `edit_epoch` 变了才重算，避免每帧跑一遍）；
//! 2. 渲染成带层级缩进的树：可折叠、可过滤、当前符号高亮跟随光标，点击跳转。

use std::collections::HashSet;

use gpui::{CursorStyle, MouseButton, MouseDownEvent, prelude::*, px, rgb};

use nn_core::{OutlineItem, SymbolKind};
use nn_ui::text_input::{TextInput, TextInputChanged};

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
    /// 被折叠的条目（按所在逻辑行记录，跨编辑相对稳定）。
    collapsed: HashSet<usize>,
    /// 面板内过滤关键字（空 = 不过滤）。
    filter: String,
}

impl OutlineState {
    /// 按需重算：标签或文档修订号变化时才跑 `nn_core::outline`。
    /// 折叠 / 过滤状态不随之清空（编辑时保持用户当前视图）。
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

    /// 缓存是否已对应给定的标签 + 修订号（供面包屑等"按需刷新"场景免拷贝）。
    pub(super) fn matches(&self, tab_id: Option<u64>, epoch: u64) -> bool {
        self.tab_id == tab_id && self.epoch == epoch
    }

    pub(super) fn filter(&self) -> &str {
        &self.filter
    }

    pub(super) fn set_filter(&mut self, filter: String) {
        self.filter = filter;
    }

    pub(super) fn is_collapsed(&self, line: usize) -> bool {
        self.collapsed.contains(&line)
    }

    pub(super) fn toggle_collapsed(&mut self, line: usize) {
        if !self.collapsed.remove(&line) {
            self.collapsed.insert(line);
        }
    }
}

impl Root {
    /// 懒创建大纲过滤输入框并订阅其变化。
    pub(super) fn ensure_outline_filter(&mut self, cx: &mut gpui::Context<Self>) {
        if self.outline_filter.is_some() {
            return;
        }
        let theme = self.theme;
        let input = cx.new(|cx| {
            let mut input = TextInput::new_compact("过滤大纲…", cx);
            input.set_theme(theme, cx);
            input
        });
        cx.subscribe(
            &input,
            |root: &mut Root, _, event: &TextInputChanged, cx| {
                root.outline.set_filter(event.0.clone());
                cx.notify();
            },
        )
        .detach();
        self.outline_filter = Some(input);
    }
}

/// 渲染大纲列表。
pub(super) fn render(root: &mut Root, cx: &mut gpui::Context<Root>) -> gpui::Div {
    root.ensure_outline_filter(cx);

    let theme = root.theme;
    let width = root.sidebar.width();
    let items = root.outline.items().to_vec();
    let filter = root.outline.filter().trim().to_lowercase();
    let filtering = !filter.is_empty();
    // 折叠集合先取快照，循环里不再借 root（闭包内要 &mut root）。
    let collapsed: HashSet<usize> = root
        .outline
        .items()
        .iter()
        .map(|item| item.line)
        .filter(|line| root.outline.is_collapsed(*line))
        .collect();
    let scroll = root.outline_scroll.clone();
    // 当前符号：光标所在行之前最近的一条（条目按行号升序）。
    let cursor_line = root
        .focused_editor()
        .map(|editor| editor.read(cx).cursor_line());
    let current_line = cursor_line.and_then(|cursor| {
        items
            .iter()
            .rev()
            .find(|item| item.line <= cursor)
            .map(|item| item.line)
    });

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

    // 隐藏栈：记录被折叠祖先的 depth；条目 depth 回到 <= 时弹出。
    let mut hidden: Vec<usize> = Vec::new();
    let mut shown = 0usize;
    for (index, item) in items.iter().enumerate() {
        while hidden.last().is_some_and(|depth| item.depth <= *depth) {
            hidden.pop();
        }
        let has_children = items
            .get(index + 1)
            .is_some_and(|next| next.depth > item.depth);
        let is_collapsed = collapsed.contains(&item.line);
        let matches = !filtering || item.label.to_lowercase().contains(&filter);
        // 过滤时平铺显示全部命中（忽略折叠）；否则按树折叠关系判断可见性。
        let visible = if filtering { true } else { hidden.is_empty() };
        if visible && matches {
            shown += 1;
            let line = item.line;
            let kind = item.kind;
            let indent = 6.0 + (item.depth.min(8) as f32) * 10.0;
            let is_current = Some(item.line) == current_line;

            let chevron = if !has_children || filtering {
                ""
            } else if is_collapsed {
                "▸"
            } else {
                "▾"
            };
            let mut chevron_cell = gpui::div()
                .flex_none()
                .w(px(12.))
                .text_color(rgb(theme.muted))
                .child(chevron.to_string());
            if has_children && !filtering {
                chevron_cell = chevron_cell
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |root, _: &MouseDownEvent, _window, cx| {
                            root.outline.toggle_collapsed(line);
                            cx.notify();
                        }),
                    );
            }

            let row = gpui::div()
                .id(("outline-row", index))
                .flex()
                .items_center()
                .gap_1()
                .h(px(20.))
                .pl(px(indent))
                .pr_2()
                .text_size(px(11.))
                .when(is_current, |row| row.bg(rgb(theme.body_bg)))
                .hover(|style| style.bg(rgb(theme.body_bg)))
                .child(chevron_cell)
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
                        .cursor(CursorStyle::PointingHand)
                        .text_color(rgb(if is_current { theme.blue } else { theme.fg }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                                root.jump_to_outline_line(line, window, cx);
                            }),
                        )
                        .child(item.label.clone()),
                );
            list = list.child(row);
        }
        if !filtering && has_children && is_collapsed && hidden.is_empty() {
            hidden.push(item.depth);
        }
    }

    if !filtering && shown == 0 && !items.is_empty() {
        list = list.child(
            gpui::div()
                .px_3()
                .py_2()
                .text_size(px(11.))
                .text_color(rgb(theme.muted))
                .child("无匹配条目"),
        );
    }

    // 顶部：过滤输入框 + 计数。
    let count_label = if filtering {
        format!("{shown} / {} 项", items.len())
    } else {
        format!("{} 项", items.len())
    };
    let filter_row = gpui::div()
        .flex()
        .items_center()
        .gap_1()
        .px_2()
        .py_1()
        .border_b_1()
        .border_color(rgb(theme.overlay))
        .child(
            gpui::div()
                .flex_1()
                .min_w(px(0.))
                .children(root.outline_filter.clone()),
        )
        .child(
            gpui::div()
                .flex_none()
                .text_size(px(10.))
                .text_color(rgb(theme.muted))
                .child(count_label),
        );

    gpui::div()
        .flex()
        .flex_col()
        .w(px(width))
        .h_full()
        .flex_none()
        .bg(rgb(theme.surface))
        .child(filter_row)
        .child(list)
}

/// 类别 → 标记颜色（函数蓝，类型绿，常量蓝，宏红，其余弱化）。
fn kind_color(theme: nn_ui::Theme, kind: SymbolKind) -> u32 {
    match kind {
        SymbolKind::Function => theme.blue,
        SymbolKind::Class
        | SymbolKind::Struct
        | SymbolKind::Enum
        | SymbolKind::Trait
        | SymbolKind::Interface => theme.green,
        SymbolKind::Constant => theme.blue,
        SymbolKind::Macro => theme.red,
        SymbolKind::Block | SymbolKind::Impl | SymbolKind::Module | SymbolKind::Section => {
            theme.muted
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_keeps_filter_and_collapse_state() {
        let mut state = OutlineState::default();
        let text = "fn alpha() {}\nstruct Beta;\n";
        assert!(state.refresh(Some(1), 1, text, "rust", 4));
        assert_eq!(state.items().len(), 2);

        state.set_filter("bet".into());
        state.toggle_collapsed(0);
        assert_eq!(state.filter(), "bet");
        assert!(state.is_collapsed(0));

        // 同一版本不重算
        assert!(!state.refresh(Some(1), 1, text, "rust", 4));
        // 新版本重算，但过滤 / 折叠状态保留
        assert!(state.refresh(Some(1), 2, "fn gamma() {}\n", "rust", 4));
        assert_eq!(state.filter(), "bet");
        assert!(state.is_collapsed(0));

        state.toggle_collapsed(0);
        assert!(!state.is_collapsed(0));
    }
}

/// 光标所在位置的大纲"面包屑"：从最内层条目回溯祖先，返回根 → 叶的标签链。
///
/// 采用"光标行之前最近一条 + 逐级找更浅 depth"的启发式；非符号/无子项时为空。
/// 最多保留最后 4 层，避免深层嵌套撑满界面。
#[cfg(test)]
pub(super) fn breadcrumb_labels(items: &[OutlineItem], cursor_line: usize) -> Vec<String> {
    breadcrumb_targets(items, cursor_line)
        .into_iter()
        .map(|(_, label)| label)
        .collect()
}

/// 同 [`breadcrumb_labels`]，但每段额外带上跳转行号（面包屑可点击用）。
pub(super) fn breadcrumb_targets(
    items: &[OutlineItem],
    cursor_line: usize,
) -> Vec<(usize, String)> {
    let Some(mut index) = items.iter().rposition(|item| item.line <= cursor_line) else {
        return Vec::new();
    };
    let mut chain: Vec<usize> = vec![index];
    loop {
        let depth = items[index].depth;
        if depth == 0 {
            break;
        }
        let mut ancestor = None;
        while index > 0 {
            index -= 1;
            if items[index].depth < depth {
                ancestor = Some(index);
                break;
            }
        }
        match ancestor {
            Some(found) => {
                index = found;
                chain.push(found);
            }
            None => break,
        }
    }
    chain.reverse();
    let start = chain.len().saturating_sub(4);
    chain[start..]
        .iter()
        .map(|&item| (items[item].line, items[item].label.clone()))
        .collect()
}

#[cfg(test)]
mod breadcrumb_tests {
    use super::{breadcrumb_labels, breadcrumb_targets};
    use nn_core::outline;

    #[test]
    fn breadcrumb_targets_carry_line_numbers() {
        let text = "impl Config {\n    fn new() {\n        let x = 1;\n    }\n}\n";
        let items = outline(text, "rust", 4, nn_core::MAX_ITEMS);
        let targets = breadcrumb_targets(&items, 2);
        assert_eq!(targets.len(), 2);
        assert_eq!(targets[0].1, "impl Config");
        assert_eq!(targets[1].1, "new");
        // 行号可用于跳转（0 起，与大纲一致）
        assert!(targets.iter().all(|(line, _)| *line < 5));
    }

    #[test]
    fn breadcrumb_walks_ancestors_for_cursor_inside_fn() {
        let text = "impl Config {\n    fn new() {\n        let x = 1;\n    }\n}\n";
        let items = outline(text, "rust", 4, nn_core::MAX_ITEMS);
        let chain = breadcrumb_labels(&items, 2);
        assert_eq!(chain, vec!["impl Config", "new"]);
    }

    #[test]
    fn breadcrumb_empty_before_any_item_and_caps_depth() {
        let text = "\n\nfn only() {}\n";
        let items = outline(text, "rust", 4, nn_core::MAX_ITEMS);
        // 光标在第 0 行、而首条在更后面 → 空
        assert!(breadcrumb_labels(&items, 0).is_empty());
        // 只保留最后 4 层
        let deep = "a\n  b\n    c\n      d\n        e\n          f\n";
        let items = nn_core::outline::structural_outline(deep, 4, nn_core::MAX_ITEMS);
        let chain = breadcrumb_labels(&items, 6);
        assert!(chain.len() <= 4);
    }
}
