//! 快速打开（`Ctrl+P`）：最近文件 + 当前文件所在目录（递归，限量）的筛选列表。
//!
//! 输入框复用 `nn_ui::TextInput`；上下键通过 `TextInputMoved` 事件移动选中项，
//! 列表只在快速打开自己的 `QuickOpen` 键位上下文里响应 Enter / 方向键，
//! 不影响查找栏与编辑器。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui::{
    CursorStyle, Entity, Focusable, MouseButton, MouseDownEvent, Subscription, prelude::*, px, rgb,
    rgba,
};
use nextnote::storage;
use nn_ui::text_input::{TextInput, TextInputChanged, TextInputMoved};

use crate::Root;

const VISIBLE_ROWS: usize = 10;
const MAX_RESULTS: usize = 200;
const MAX_SCAN_FILES: usize = 2000;
const MAX_DEPTH: usize = 4;

/// 快速打开面板状态（关闭即整体丢弃，订阅随之解除）。
pub(super) struct QuickOpenState {
    input: Entity<TextInput>,
    items: Vec<QuickItem>,
    filtered: Vec<usize>,
    selected: usize,
    _subscriptions: Vec<Subscription>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct QuickItem {
    path: PathBuf,
    /// 文件名。
    label: String,
    /// 相对扫描根目录的路径（少了就是全路径）。
    detail: String,
}

/// 打开（已打开则关闭）快速打开面板。
pub(super) fn open(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    if root.quick_open.is_some() {
        close(root, window, cx);
        return;
    }
    if root.modal_open() {
        return;
    }
    let active_dir = root
        .active_editor()
        .and_then(|editor| editor.read(cx).meta().path.clone())
        .and_then(|path| path.parent().map(Path::to_path_buf));
    let items = collect_items(active_dir.as_deref());
    let filtered = filter_items(&items, "");
    let theme = root.theme;
    let input = cx.new(|cx| {
        let mut input = TextInput::new_compact("输入文件名过滤…", cx);
        input.set_theme(theme, cx);
        input
    });
    let subscriptions = vec![
        cx.subscribe(
            &input,
            |root: &mut Root, _, event: &TextInputChanged, cx| {
                root.quick_open_filter(event.0.clone(), cx)
            },
        ),
        cx.subscribe(&input, |root: &mut Root, _, event: &TextInputMoved, cx| {
            root.quick_open_move(event.0, cx)
        }),
    ];
    let focus = input.read(cx).focus_handle(cx);
    window.focus(&focus);
    root.open_menu = None;
    root.quick_open = Some(QuickOpenState {
        input,
        items,
        filtered,
        selected: 0,
        _subscriptions: subscriptions,
    });
    cx.notify();
}

pub(super) fn close(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    if root.quick_open.take().is_none() {
        return;
    }
    root.focus_active(window, cx);
    cx.notify();
}

/// 打开当前选中项。
pub(super) fn accept(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    let path = root.quick_open.as_ref().and_then(|state| {
        state
            .filtered
            .get(state.selected)
            .and_then(|index| state.items.get(*index))
            .map(|item| item.path.clone())
    });
    let Some(path) = path else {
        return;
    };
    close(root, window, cx);
    if root.open_path(path, cx) {
        root.focus_active(window, cx);
        root.sync_window_title(window, cx);
    }
    cx.notify();
}

/// 点击某一行：选中并打开。
pub(super) fn select(
    root: &mut Root,
    visible_index: usize,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<Root>,
) {
    let Some(state) = root.quick_open.as_mut() else {
        return;
    };
    if visible_index < state.filtered.len() {
        state.selected = visible_index;
    }
    accept(root, window, cx);
}

impl Root {
    fn quick_open_filter(&mut self, query: String, cx: &mut gpui::Context<Self>) {
        let Some(state) = self.quick_open.as_mut() else {
            return;
        };
        state.filtered = filter_items(&state.items, &query);
        state.selected = 0;
        cx.notify();
    }

    fn quick_open_move(&mut self, delta: i32, cx: &mut gpui::Context<Self>) {
        let Some(state) = self.quick_open.as_mut() else {
            return;
        };
        if state.filtered.is_empty() {
            return;
        }
        state.selected = move_selection(state.selected, state.filtered.len(), delta);
        cx.notify();
    }
}

/// 列表选中项循环移动。
fn move_selection(current: usize, len: usize, delta: i32) -> usize {
    if len == 0 {
        return 0;
    }
    let len = len as i64;
    ((current as i64 + i64::from(delta)).rem_euclid(len)) as usize
}

/// 子序列匹配度（越小越好，返回负的间隔惩罚）；不匹配返回 None。
///
/// 用于模糊快速打开：`mr` 能命中 `main.rs`。
fn subsequence_score(text: &str, query: &str) -> Option<i32> {
    let chars: Vec<char> = text.chars().collect();
    let mut cursor = 0usize;
    let mut prev: Option<usize> = None;
    let mut score = 0i32;
    for q in query.chars() {
        let mut matched = None;
        while cursor < chars.len() {
            if chars[cursor] == q {
                matched = Some(cursor);
                cursor += 1;
                break;
            }
            cursor += 1;
        }
        let pos = matched?;
        match prev {
            Some(p) => score -= (pos - p - 1) as i32 * 5, // 间隔惩罚
            None => score -= pos as i32 * 2,              // 起点越靠前越好
        }
        prev = Some(pos);
    }
    Some(score)
}

/// 单条目的匹配分（越高越靠前）：文件名子串 > 文件名子序列 > 路径子串。
fn score(label: &str, detail: &str, query: &str) -> Option<i32> {
    let label_l = label.to_lowercase();
    if let Some(pos) = label_l.find(query) {
        let prefix_bonus = if pos == 0 { 200 } else { 0 };
        return Some(1000 + prefix_bonus - pos as i32);
    }
    if let Some(sub) = subsequence_score(&label_l, query) {
        return Some(600 + sub);
    }
    if detail.to_lowercase().contains(query) {
        return Some(300);
    }
    None
}

/// 筛选并排序：文件名命中优先，其次文件名子序列，最后路径命中；空查询返回前 N 项。
fn filter_items(items: &[QuickItem], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return (0..items.len()).take(MAX_RESULTS).collect();
    }
    let mut scored: Vec<(i32, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| score(&item.label, &item.detail, &query).map(|s| (s, index)))
        .collect();
    // 分数降序；同分按原始顺序稳定。
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(MAX_RESULTS)
        .map(|(_, index)| index)
        .collect()
}

/// 最近文件在前，当前目录（递归扫描）在后，按路径去重。
fn collect_items(active_dir: Option<&Path>) -> Vec<QuickItem> {
    let mut items = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for path in storage::load_recents() {
        if !path.is_file() {
            continue;
        }
        let key = nn_platform::normalize_path_key(&path);
        if !seen.insert(key) {
            continue;
        }
        items.push(make_item(&path, None));
    }
    let root = active_dir
        .map(Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok());
    if let Some(root) = root {
        for path in scan_dir(&root) {
            let key = nn_platform::normalize_path_key(&path);
            if seen.insert(key) {
                items.push(make_item(&path, Some(&root)));
            }
        }
    }
    items
}

fn make_item(path: &Path, root: Option<&Path>) -> QuickItem {
    let label = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let detail = root
        .and_then(|root| path.strip_prefix(root).ok())
        .map(|relative| relative.display().to_string())
        .filter(|relative| *relative != label)
        .unwrap_or_else(|| {
            path.parent()
                .map(|parent| parent.display().to_string())
                .unwrap_or_default()
        });
    QuickItem {
        path: path.to_path_buf(),
        label,
        detail,
    }
}

/// 递归扫描目录（跳过隐藏目录与常见构建/依赖目录，限量）。
fn scan_dir(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    walk(root, 0, &mut files);
    files.sort();
    files
}

fn walk(dir: &Path, depth: usize, files: &mut Vec<PathBuf>) {
    if depth > MAX_DEPTH || files.len() >= MAX_SCAN_FILES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(Result::ok).collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if files.len() >= MAX_SCAN_FILES {
            return;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if name.starts_with('.') || is_heavy_dir(&name) {
                continue;
            }
            walk(&path, depth + 1, files);
        } else if file_type.is_file() {
            files.push(path);
        }
    }
}

fn is_heavy_dir(name: &str) -> bool {
    matches!(
        name,
        "target" | "node_modules" | "vendor" | "dist" | "build" | "out" | ".git"
    )
}

// ---------------------------------------------------------------------------
// 渲染
// ---------------------------------------------------------------------------

pub(super) fn render(root: &Root, cx: &mut gpui::Context<Root>) -> Option<gpui::AnyElement> {
    let state = root.quick_open.as_ref()?;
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
                .child("没有匹配的文件"),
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
                .id(("quick-row", visible))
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
                        .child(item.detail.clone()),
                ),
        );
    }

    let hint = if state.filtered.is_empty() {
        "Esc 关闭"
    } else {
        "↑↓ 选择 · Enter 打开 · Esc 关闭"
    };
    let card = gpui::div()
        .id("quick-open")
        .key_context("QuickOpen")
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
                    .child(format!("{} 个文件 · {hint}", total)),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn item(label: &str, detail: &str) -> QuickItem {
        QuickItem {
            path: PathBuf::from(format!("/tmp/{detail}/{label}")),
            label: label.to_string(),
            detail: detail.to_string(),
        }
    }

    #[test]
    fn filter_prefers_name_hits_and_is_case_insensitive() {
        let items = vec![
            item("readme.md", "docs"),
            item("main.rs", "src/readme_helper"),
            item("lib.rs", "src"),
        ];
        assert_eq!(filter_items(&items, "README"), vec![0, 1]);
        assert_eq!(
            filter_items(&items, "src"),
            vec![1, 2],
            "路径命中排在文件名之后"
        );
        assert_eq!(filter_items(&items, "").len(), 3);
        assert!(filter_items(&items, "不存在").is_empty());
    }

    #[test]
    fn filter_fuzzy_subsequence_matches_initials() {
        let items = vec![
            item("main.rs", "src"),
            item("mod.rs", "src"),
            item("readme.md", "docs"),
        ];
        // "mr" 按子序列命中 main.rs / mod.rs，不命中 readme.md
        let hits = filter_items(&items, "mr");
        assert!(hits.contains(&0));
        assert!(hits.contains(&1));
        assert!(!hits.contains(&2));
    }

    #[test]
    fn filter_ranks_prefix_substring_above_path_hit() {
        let items = vec![item("other.rs", "src/main_helper"), item("main.rs", "src")];
        // "main" 在 main.rs 是前缀子串，应排在仅路径命中的 other.rs 之前
        assert_eq!(filter_items(&items, "main"), vec![1, 0]);
    }

    #[test]
    fn selection_wraps_both_directions() {
        assert_eq!(move_selection(0, 3, 1), 1);
        assert_eq!(move_selection(2, 3, 1), 0);
        assert_eq!(move_selection(0, 3, -1), 2);
        assert_eq!(move_selection(5, 0, 1), 0);
    }

    #[test]
    fn scan_skips_heavy_and_hidden_directories() {
        let dir =
            std::env::temp_dir().join(format!("nextnote-quickopen-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/nested")).unwrap();
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::create_dir_all(dir.join("vendor")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "").unwrap();
        std::fs::write(dir.join("src/nested/lib.rs"), "").unwrap();
        std::fs::write(dir.join("README.md"), "").unwrap();
        std::fs::write(dir.join("target/junk.rs"), "").unwrap();
        std::fs::write(dir.join(".git/config"), "").unwrap();
        std::fs::write(dir.join("vendor/crate.rs"), "").unwrap();

        let files = scan_dir(&dir);
        let names: Vec<String> = files
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert!(names.contains(&"main.rs".to_string()));
        assert!(names.contains(&"lib.rs".to_string()), "应递归进普通子目录");
        assert!(names.contains(&"README.md".to_string()));
        assert!(!names.contains(&"junk.rs".to_string()), "跳过 target");
        assert!(!names.contains(&"crate.rs".to_string()), "跳过 vendor");
        assert_eq!(names.iter().filter(|name| *name == "config").count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn item_detail_is_relative_to_scan_root() {
        let dir = Path::new("/tmp/project");
        let item = make_item(Path::new("/tmp/project/src/main.rs"), Some(dir));
        assert_eq!(item.label, "main.rs");
        assert_eq!(item.detail, "src/main.rs");
        // 不在根目录下时退回父目录
        let outside = make_item(Path::new("/tmp/other/a.md"), Some(dir));
        assert_eq!(outside.detail, "/tmp/other");
    }
}
