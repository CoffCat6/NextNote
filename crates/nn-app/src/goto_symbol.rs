//! Go to Symbol（`Ctrl+T`）：跨文件列出工作区符号，过滤后跳转到 `文件:行`。
//!
//! 同步限量扫描（深度 / 文件数 / 读取大小均有上限），复用 `nn_core::outline`
//! 的语言符号提取；定位走 `open_path` + `restore_cursor`。

use std::path::{Path, PathBuf};

use gpui::{
    CursorStyle, Entity, Focusable, MouseButton, MouseDownEvent, Subscription, prelude::*, px, rgb,
    rgba,
};
use nn_ui::text_input::{TextInput, TextInputChanged, TextInputMoved};

use crate::Root;

const VISIBLE_ROWS: usize = 10;
const MAX_SCAN_FILES: usize = 800;
const MAX_READ_BYTES: u64 = 256 * 1024;
const MAX_DEPTH: usize = 5;
const MAX_RESULTS: usize = 3000;

pub(super) struct GotoSymbolState {
    input: Entity<TextInput>,
    items: Vec<SymbolItem>,
    filtered: Vec<usize>,
    selected: usize,
    _subscriptions: Vec<Subscription>,
}

struct SymbolItem {
    path: PathBuf,
    label: String,
    line: usize,
    marker: &'static str,
}

pub(super) fn open(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    if root.goto_symbol.is_some() {
        close(root, window, cx);
        return;
    }
    if root.modal_open() {
        return;
    }
    let root_dir = root
        .active_editor()
        .and_then(|editor| editor.read(cx).meta().path.clone())
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .or_else(|| std::env::current_dir().ok());
    let items = collect_symbols(root_dir.as_deref());
    let filtered = filter_items(&items, "");
    let theme = root.theme;
    let input = cx.new(|cx| {
        let mut input = TextInput::new_compact("跳转到符号…", cx);
        input.set_theme(theme, cx);
        input
    });
    let subscriptions = vec![
        cx.subscribe(
            &input,
            |root: &mut Root, _, event: &TextInputChanged, cx| {
                root.goto_symbol_filter(event.0.clone(), cx)
            },
        ),
        cx.subscribe(&input, |root: &mut Root, _, event: &TextInputMoved, cx| {
            root.goto_symbol_move(event.0, cx)
        }),
    ];
    let focus = input.read(cx).focus_handle(cx);
    window.focus(&focus);
    root.open_menu = None;
    root.goto_symbol = Some(GotoSymbolState {
        input,
        items,
        filtered,
        selected: 0,
        _subscriptions: subscriptions,
    });
    cx.notify();
}

pub(super) fn close(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    if root.goto_symbol.take().is_none() {
        return;
    }
    root.focus_active(window, cx);
    cx.notify();
}

pub(super) fn accept(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    let target = root.goto_symbol.as_ref().and_then(|state| {
        state
            .filtered
            .get(state.selected)
            .and_then(|index| state.items.get(*index))
            .map(|item| (item.path.clone(), item.line))
    });
    let Some((path, line)) = target else {
        return;
    };
    close(root, window, cx);
    if root.open_path(path, cx) {
        if let Some(editor) = root.active_editor() {
            editor.update(cx, |editor, cx| editor.restore_cursor(line, 0, cx));
        }
        root.focus_active(window, cx);
        root.sync_window_title(window, cx);
    }
    cx.notify();
}

pub(super) fn select(
    root: &mut Root,
    visible_index: usize,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<Root>,
) {
    if let Some(state) = root.goto_symbol.as_mut()
        && visible_index < state.filtered.len()
    {
        state.selected = visible_index;
    }
    accept(root, window, cx);
}

impl Root {
    fn goto_symbol_filter(&mut self, query: String, cx: &mut gpui::Context<Self>) {
        let Some(state) = self.goto_symbol.as_mut() else {
            return;
        };
        state.filtered = filter_items(&state.items, &query);
        state.selected = 0;
        cx.notify();
    }

    fn goto_symbol_move(&mut self, delta: i32, cx: &mut gpui::Context<Self>) {
        let Some(state) = self.goto_symbol.as_mut() else {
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

fn filter_items(items: &[SymbolItem], query: &str) -> Vec<usize> {
    let query = query.trim();
    if query.is_empty() {
        return (0..items.len()).collect();
    }
    let mut scored: Vec<(i32, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            crate::fuzzy::fuzzy_score(&item.label, query).map(|score| (score, index))
        })
        .collect();
    // 得分高的靠前；同分保持原顺序（稳定）。
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, index)| index).collect()
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > MAX_DEPTH || out.len() >= MAX_SCAN_FILES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_SCAN_FILES {
            return;
        }
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || is_heavy_dir(&name) {
                continue;
            }
            walk(&path, depth + 1, out);
        } else if file_type.is_file() {
            out.push(path);
        }
    }
}

fn is_heavy_dir(name: &str) -> bool {
    matches!(
        name,
        "target" | "node_modules" | "vendor" | "dist" | "build" | "out" | ".git"
    )
}

fn collect_symbols(root: Option<&Path>) -> Vec<SymbolItem> {
    let mut items = Vec::new();
    let Some(root) = root else {
        return items;
    };
    let mut files = Vec::new();
    walk(root, 0, &mut files);
    for path in files {
        if items.len() >= MAX_RESULTS {
            break;
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_READ_BYTES {
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        if bytes.contains(&0) {
            continue; // 二进制
        }
        let text = String::from_utf8_lossy(&bytes);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let head: String = text.chars().take(4096).collect();
        let language = nn_core::detect_language(&name, &head);
        if language.id == nn_core::PLAIN.id {
            continue;
        }
        for item in nn_core::outline::outline(&text, language.id, 4, 2000) {
            if items.len() >= MAX_RESULTS {
                break;
            }
            items.push(SymbolItem {
                path: path.clone(),
                label: item.label,
                line: item.line,
                marker: item.kind.marker(),
            });
        }
    }
    items
}

pub(super) fn render(root: &Root, cx: &mut gpui::Context<Root>) -> Option<gpui::AnyElement> {
    let state = root.goto_symbol.as_ref()?;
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
                .child("没有匹配的符号"),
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
        rows = rows.child(
            gpui::div()
                .id(("sym-row", visible))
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
                        .w(px(16.))
                        .text_size(px(10.))
                        .text_color(rgb(theme.muted))
                        .child(item.marker),
                )
                .child(
                    gpui::div()
                        .text_size(px(12.))
                        .text_color(rgb(if selected { theme.blue } else { theme.fg }))
                        .child(item.label.clone()),
                )
                .child(
                    gpui::div()
                        .flex_1()
                        .text_size(px(10.))
                        .text_color(rgb(theme.muted))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(format!(
                            "{}:{}",
                            item.path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default(),
                            item.line + 1
                        )),
                ),
        );
    }

    let card = gpui::div()
        .id("goto-symbol")
        .key_context("GotoSymbol")
        .w(px(560.))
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
                    .child(format!("{total} 个符号 · ↑↓ 选择 · Enter 跳转 · Esc 关闭")),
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
