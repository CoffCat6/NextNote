//! 命令面板（Ctrl+Shift+P）：列出全部菜单命令，模糊过滤、上下选择、Enter 执行。

use gpui::{
    CursorStyle, Entity, Focusable, MouseButton, MouseDownEvent, Subscription, prelude::*, px, rgb,
    rgba,
};
use nn_ui::text_input::{TextInput, TextInputChanged, TextInputMoved};

use crate::Root;
use crate::menu_bar::{self, MenuCommand};

const VISIBLE_ROWS: usize = 10;

pub(super) struct CommandPaletteState {
    input: Entity<TextInput>,
    items: Vec<PaletteItem>,
    filtered: Vec<usize>,
    selected: usize,
    _subscriptions: Vec<Subscription>,
}

struct PaletteItem {
    label: &'static str,
    shortcut: Option<&'static str>,
    command: MenuCommand,
}

pub(super) fn open(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    if root.command_palette.is_some() {
        close(root, window, cx);
        return;
    }
    if root.modal_open() {
        return;
    }
    let items: Vec<PaletteItem> = menu_bar::all_commands()
        .into_iter()
        .map(|(label, shortcut, command)| PaletteItem {
            label,
            shortcut,
            command,
        })
        .collect();
    let filtered = filter_items(&items, "");
    let theme = root.theme;
    let input = cx.new(|cx| {
        let mut input = TextInput::new_compact("输入命令…", cx);
        input.set_theme(theme, cx);
        input
    });
    let subscriptions = vec![
        cx.subscribe(
            &input,
            |root: &mut Root, _, event: &TextInputChanged, cx| {
                root.command_palette_filter(event.0.clone(), cx)
            },
        ),
        cx.subscribe(&input, |root: &mut Root, _, event: &TextInputMoved, cx| {
            root.command_palette_move(event.0, cx)
        }),
    ];
    let focus = input.read(cx).focus_handle(cx);
    window.focus(&focus);
    root.open_menu = None;
    root.command_palette = Some(CommandPaletteState {
        input,
        items,
        filtered,
        selected: 0,
        _subscriptions: subscriptions,
    });
    cx.notify();
}

pub(super) fn close(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    if root.command_palette.take().is_none() {
        return;
    }
    root.focus_active(window, cx);
    cx.notify();
}

pub(super) fn accept(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    let command = root.command_palette.as_ref().and_then(|state| {
        state
            .filtered
            .get(state.selected)
            .and_then(|index| state.items.get(*index))
            .map(|item| item.command)
    });
    let Some(command) = command else {
        return;
    };
    close(root, window, cx);
    menu_bar::execute(root, command, window, cx);
    cx.notify();
}

pub(super) fn select(
    root: &mut Root,
    visible_index: usize,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<Root>,
) {
    if let Some(state) = root.command_palette.as_mut()
        && visible_index < state.filtered.len()
    {
        state.selected = visible_index;
    }
    accept(root, window, cx);
}

impl Root {
    fn command_palette_filter(&mut self, query: String, cx: &mut gpui::Context<Self>) {
        let Some(state) = self.command_palette.as_mut() else {
            return;
        };
        state.filtered = filter_items(&state.items, &query);
        state.selected = 0;
        cx.notify();
    }

    fn command_palette_move(&mut self, delta: i32, cx: &mut gpui::Context<Self>) {
        let Some(state) = self.command_palette.as_mut() else {
            return;
        };
        if state.filtered.is_empty() {
            return;
        }
        let len = state.filtered.len() as i64;
        state.selected = ((state.selected as i64 + i64::from(delta)).rem_euclid(len)) as usize;
        cx.notify();
    }
}

fn filter_items(items: &[PaletteItem], query: &str) -> Vec<usize> {
    let query = query.trim();
    if query.is_empty() {
        return (0..items.len()).collect();
    }
    let mut scored: Vec<(i32, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            crate::fuzzy::fuzzy_score(item.label, query).map(|score| (score, index))
        })
        .collect();
    // 得分高的靠前；同分保持原顺序（稳定）。
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, index)| index).collect()
}

pub(super) fn render(root: &Root, cx: &mut gpui::Context<Root>) -> Option<gpui::AnyElement> {
    let state = root.command_palette.as_ref()?;
    let theme = root.theme;
    let total = state.filtered.len();
    let start = if state.selected >= VISIBLE_ROWS {
        state.selected + 1 - VISIBLE_ROWS
    } else {
        0
    };
    let end = (start + VISIBLE_ROWS).min(total);

    let mut rows = gpui::div().flex().flex_col().py_1();
    if total == 0 {
        rows = rows.child(
            gpui::div()
                .px_3()
                .py_2()
                .text_size(px(11.))
                .text_color(rgb(theme.muted))
                .child("没有匹配的命令"),
        );
    }
    for visible in start..end {
        let Some(item) = state
            .filtered
            .get(visible)
            .and_then(|index| state.items.get(*index))
        else {
            continue;
        };
        let selected = visible == state.selected;
        let mut row = gpui::div()
            .id(("cmd-row", visible))
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .bg(rgb(if selected {
                theme.body_bg
            } else {
                theme.surface
            }))
            .hover(|style| style.bg(rgb(theme.body_bg)))
            .cursor(CursorStyle::PointingHand)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                    select(root, visible, window, cx)
                }),
            )
            .child(
                gpui::div()
                    .flex_1()
                    .text_size(px(12.))
                    .text_color(rgb(if selected { theme.blue } else { theme.fg }))
                    .child(item.label),
            );
        if let Some(shortcut) = item.shortcut {
            row = row.child(
                gpui::div()
                    .flex_none()
                    .text_size(px(10.))
                    .text_color(rgb(theme.muted))
                    .child(shortcut),
            );
        }
        rows = rows.child(row);
    }

    let card = gpui::div()
        .id("command-palette")
        .key_context("CommandPalette")
        .w(px(520.))
        .rounded(px(8.))
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.overlay))
        .shadow_lg()
        .flex()
        .flex_col()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
        )
        .child(
            gpui::div().p_4().child(state.input.clone()).child(
                gpui::div()
                    .pt_1()
                    .text_size(px(10.))
                    .text_color(rgb(theme.muted))
                    .child(format!(
                        "{} 条命令 · ↑↓ 选择 · Enter 执行 · Esc 关闭",
                        total
                    )),
            ),
        )
        .child(gpui::div().h(px(1.)).bg(rgb(theme.overlay)))
        .child(rows);

    Some(
        gpui::div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .justify_center()
            .items_start()
            .pt(px(64.))
            .bg(rgba(theme.modal_backdrop))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _: &MouseDownEvent, window, cx| close(root, window, cx)),
            )
            .child(card)
            .into_any_element(),
    )
}
