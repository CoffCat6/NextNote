//! 全局搜索（`Ctrl+Shift+F`）：工作区内递归查找并跳转结果。
//!
//! 扫描复用 nn-app 侧的目录遍历约定（跳过隐藏 / 构建目录、限量），
//! 匹配复用 nn-engine 的 `find_all_with_search`（大小写 / 全词 / 正则）。
//! 结果面板点击或 Enter 打开文件并定位到首个匹配行。

use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use globset::{Glob, GlobSet, GlobSetBuilder};
use gpui::{
    CursorStyle, Entity, Focusable, MouseButton, MouseDownEvent, Subscription, Task, prelude::*,
    px, rgb, rgba,
};
use nn_core::TextDocument;
use nn_engine::{History, SearchOptions, Selection};
use nn_ui::text_input::{TextInput, TextInputChanged, TextInputMoved};

use crate::Root;

const VISIBLE_ROWS: usize = 9;
const MAX_RESULTS: usize = 2000;
const MAX_SCAN_FILES: usize = 4000;
const MAX_DEPTH: usize = 6;
/// 单个结果行文本长度上限（长行只展示命中附近片段）。
const SNIPPET_CONTEXT: usize = 48;

pub(super) struct GlobalSearchState {
    input: Entity<TextInput>,
    replace_input: Entity<TextInput>,
    include_input: Entity<TextInput>,
    exclude_input: Entity<TextInput>,
    query: String,
    replacement: String,
    /// 只搜索匹配的路径（glob，逗号分隔）；空 = 不限。
    include: String,
    /// 排除匹配的路径（glob，逗号分隔）；空 = 不排除。
    exclude: String,
    case_sensitive: bool,
    whole_word: bool,
    use_regex: bool,
    /// 替换时保留原文大小写。
    preserve_case: bool,
    results: Vec<SearchHit>,
    /// 展开前的扁平 (结果索引, 该行第几个匹配)。
    pub(super) filtered: Vec<usize>,
    selected: usize,
    /// 「全部替换」是否已进入二次确认（防误触逐文件写盘）。
    confirm_replace: bool,
    /// 上一次替换的结果提示。
    message: Option<String>,
    /// 后台扫描进度：(已扫描文件数, 命中条数)；None = 当前没有扫描在跑。
    progress: Option<(usize, usize)>,
    /// 扫描取消标志（关闭面板 / 发起新搜索时置位，后台线程下一轮退出）。
    cancel: Arc<AtomicBool>,
    /// 轮询后台消息的任务句柄（Drop 即取消）。
    _task: Option<Task<()>>,
    _subscription: Vec<Subscription>,
}

/// 后台扫描线程 → UI 的消息。
enum SearchMsg {
    /// 已扫描文件数、当前命中条数。
    Progress(usize, usize),
    /// 扫描完成（携带最终结果；被取消时只含已收集部分）。
    Done(Vec<SearchHit>),
}

#[derive(Debug, Clone)]
struct SearchHit {
    path: PathBuf,
    /// 命中所在行（0 起）与该行文本。
    line: usize,
    line_text: String,
    /// 该行上的全部匹配（行内字节范围）。
    matches: Vec<Range<usize>>,
}

pub(super) fn open(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    if root.global_search.is_some() {
        close(root, window, cx);
        return;
    }
    if root.modal_open() {
        return;
    }
    let theme = root.theme;
    let input = cx.new(|cx| {
        let mut input = TextInput::new_compact("搜索工作区…", cx);
        input.set_theme(theme, cx);
        input
    });
    let replace_input = cx.new(|cx| {
        let mut input = TextInput::new_compact("替换为…", cx);
        input.set_theme(theme, cx);
        input
    });
    let include_input = cx.new(|cx| {
        let mut input = TextInput::new_compact("包含 glob（如 src/**/*.rs）", cx);
        input.set_theme(theme, cx);
        input
    });
    let exclude_input = cx.new(|cx| {
        let mut input = TextInput::new_compact("排除 glob（如 **/*.lock）", cx);
        input.set_theme(theme, cx);
        input
    });
    let subscriptions = vec![
        cx.subscribe(
            &include_input,
            |root: &mut Root, _, event: &TextInputChanged, cx| {
                if let Some(state) = root.global_search.as_mut() {
                    state.include = event.0.clone();
                }
                cx.notify();
            },
        ),
        cx.subscribe(
            &exclude_input,
            |root: &mut Root, _, event: &TextInputChanged, cx| {
                if let Some(state) = root.global_search.as_mut() {
                    state.exclude = event.0.clone();
                }
                cx.notify();
            },
        ),
        cx.subscribe(
            &input,
            |root: &mut Root, _, event: &TextInputChanged, cx| {
                let query = event.0.clone();
                if let Some(state) = root.global_search.as_mut() {
                    state.query = query;
                    state.selected = 0;
                    state.confirm_replace = false;
                }
                cx.notify();
            },
        ),
        cx.subscribe(&input, |root: &mut Root, _, event: &TextInputMoved, cx| {
            if let Some(state) = root.global_search.as_mut() {
                state.selected = move_selection(state.selected, state.filtered.len(), event.0);
                cx.notify();
            }
        }),
        cx.subscribe(
            &replace_input,
            |root: &mut Root, _, event: &TextInputChanged, cx| {
                if let Some(state) = root.global_search.as_mut() {
                    state.replacement = event.0.clone();
                    state.confirm_replace = false;
                }
                cx.notify();
            },
        ),
    ];
    let focus = input.read(cx).focus_handle(cx);
    window.focus(&focus);
    root.open_menu = None;
    root.global_search = Some(GlobalSearchState {
        input,
        replace_input,
        include_input,
        exclude_input,
        query: String::new(),
        replacement: String::new(),
        include: String::new(),
        exclude: String::new(),
        case_sensitive: true,
        whole_word: false,
        use_regex: false,
        preserve_case: false,
        results: Vec::new(),
        filtered: Vec::new(),
        selected: 0,
        confirm_replace: false,
        message: None,
        progress: None,
        cancel: Arc::new(AtomicBool::new(false)),
        _task: None,
        _subscription: subscriptions,
    });
    cx.notify();
}

pub(super) fn close(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    let Some(state) = root.global_search.take() else {
        return;
    };
    // 通知后台线程下一轮退出（若仍在扫描），并让轮询任务随状态一起 Drop。
    state.cancel.store(true, Ordering::Relaxed);
    root.focus_active(window, cx);
    cx.notify();
}

/// Enter：执行搜索；已有结果时打开选中项。
pub(super) fn accept(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    let Some(state) = root.global_search.as_mut() else {
        return;
    };
    if state.filtered.is_empty() {
        run_search(root, window, cx);
        return;
    }
    let selected = state.selected;
    let entry = state.filtered.get(selected).copied();
    if let Some(entry) = entry {
        open_result(root, entry, window, cx);
    }
}

/// 点击某一行：选中并打开。
pub(super) fn select(
    root: &mut Root,
    visible_index: usize,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<Root>,
) {
    let Some(state) = root.global_search.as_mut() else {
        return;
    };
    if visible_index < state.filtered.len() {
        state.selected = visible_index;
    }
    let entry = state.filtered.get(visible_index).copied();
    if let Some(entry) = entry {
        open_result(root, entry, window, cx);
    }
}

fn open_result(
    root: &mut Root,
    entry: usize,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<Root>,
) {
    let Some(state) = root.global_search.as_ref() else {
        return;
    };
    let Some(hit) = state.results.get(entry) else {
        return;
    };
    let path = hit.path.clone();
    let line = hit.line;
    // 关面板再打开，避免 modal 互斥挡住后续焦点切换（顺带取消可能还在跑的扫描）
    if let Some(state) = root.global_search.take() {
        state.cancel.store(true, Ordering::Relaxed);
    }
    if root.open_path(path, cx) {
        if let Some(editor) = root.active_editor() {
            editor.update(cx, |editor, cx| {
                editor.restore_cursor(line, 0, cx);
            });
        }
        root.focus_active(window, cx);
        root.sync_window_title(window, cx);
    }
    cx.notify();
}

impl Root {
    pub(super) fn global_search_toggle_option(
        &mut self,
        option: GlobalSearchOption,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some(state) = self.global_search.as_mut() else {
            return;
        };
        match option {
            GlobalSearchOption::Case => state.case_sensitive = !state.case_sensitive,
            GlobalSearchOption::Word => state.whole_word = !state.whole_word,
            GlobalSearchOption::Regex => state.use_regex = !state.use_regex,
            GlobalSearchOption::PreserveCase => state.preserve_case = !state.preserve_case,
        }
        state.confirm_replace = false;
        cx.notify();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GlobalSearchOption {
    Case,
    Word,
    Regex,
    PreserveCase,
}

fn run_search(root: &mut Root, _window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    let Some(state) = root.global_search.as_mut() else {
        return;
    };
    let query = state.query.clone();
    let Some(workspace) = root.sidebar.root().map(|path| path.to_path_buf()) else {
        state.results.clear();
        state.filtered.clear();
        state.selected = 0;
        state.progress = None;
        state.message = Some("未打开文件夹：请先在文件树中打开一个文件夹".into());
        cx.notify();
        return;
    };
    let opts = SearchOptions {
        case_sensitive: state.case_sensitive,
        whole_word: state.whole_word,
        use_regex: state.use_regex,
        preserve_case: state.preserve_case,
        scope: None,
    };
    if query.is_empty() {
        state.results.clear();
        state.filtered.clear();
        state.selected = 0;
        state.progress = None;
        state._task = None;
        state.cancel.store(true, Ordering::Relaxed);
        cx.notify();
        return;
    }
    // 取消上一轮扫描（换关键字连按时不让旧结果覆盖新结果）
    state.cancel.store(true, Ordering::Relaxed);
    let cancel = Arc::new(AtomicBool::new(false));
    state.cancel = cancel.clone();
    let opts_for_task = opts.clone();
    let query_for_task = query.clone();
    state.progress = Some((0, 0));
    state.message = None;
    let include_globs = build_globs(&state.include);
    let exclude_globs = build_globs(&state.exclude);

    // 扫描在后台线程跑，UI 只轮询消息：中型仓库（数千文件）不会卡住输入与滚动。
    let (tx, rx) = std::sync::mpsc::channel::<SearchMsg>();
    std::thread::spawn(move || {
        let mut last_report = 0usize;
        let mut last_hits = 0usize;
        let results = search_workspace_with(
            &workspace,
            &query_for_task,
            &opts_for_task,
            include_globs.as_ref(),
            exclude_globs.as_ref(),
            &cancel,
            |scanned, hits| {
                // 每 32 个文件或命中数变化时上报一次，避免消息过多
                if scanned.saturating_sub(last_report) >= 32 || hits != last_hits {
                    last_report = scanned;
                    last_hits = hits;
                    let _ = tx.send(SearchMsg::Progress(scanned, hits));
                }
            },
        );
        let _ = tx.send(SearchMsg::Done(results));
    });

    let task = cx.spawn(async move |this, cx| {
        loop {
            while let Ok(message) = rx.try_recv() {
                let mut finished = false;
                let alive = this
                    .update(cx, |root, cx| {
                        let Some(state) = root.global_search.as_mut() else {
                            return false;
                        };
                        match message {
                            SearchMsg::Progress(scanned, hits) => {
                                state.progress = Some((scanned, hits));
                            }
                            SearchMsg::Done(results) => {
                                state.progress = None;
                                state.filtered = (0..results.len()).collect();
                                state.results = results;
                                state.selected = 0;
                                state.confirm_replace = false;
                                finished = true;
                            }
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    return;
                }
                if finished {
                    return;
                }
            }
            cx.background_executor()
                .timer(Duration::from_millis(50))
                .await;
        }
    });
    if let Some(state) = root.global_search.as_mut() {
        state._task = Some(task);
    }
    cx.notify();
}

/// 同步版 presearch（仅自测用）：不经过后台线程，扫描完成后直接填入结果。
///
/// 自测里调用点位于同步函数中，无法等待异步任务；这里直接复用同一套
/// 扫描与匹配逻辑（`search_workspace_with`），保证断言看到的结果与真实链路一致。
pub(super) fn presearch_sync(
    root: &mut Root,
    _window: &mut gpui::Window,
    cx: &mut gpui::Context<Root>,
    query: &str,
    replacement: &str,
) {
    let Some(state) = root.global_search.as_mut() else {
        return;
    };
    state.query = query.to_string();
    state.replacement = replacement.to_string();
    state.confirm_replace = false;
    let opts = SearchOptions {
        case_sensitive: state.case_sensitive,
        whole_word: state.whole_word,
        use_regex: state.use_regex,
        preserve_case: state.preserve_case,
        scope: None,
    };
    let Some(workspace) = root.sidebar.root().map(|path| path.to_path_buf()) else {
        return;
    };
    let results = search_workspace(&workspace, query, &opts);
    if let Some(state) = root.global_search.as_mut() {
        state.filtered = (0..results.len()).collect();
        state.results = results;
        state.selected = 0;
        state.progress = None;
    }
    cx.notify();
}

/// 跳过二次确认直接执行跨文件替换（自测入口用）。
pub(super) fn replace_all_now(
    root: &mut Root,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<Root>,
) {
    replace_all(root, window, cx);
}

/// 「全部替换」按钮：首次点击进入确认态，再次点击执行。
pub(super) fn request_replace(
    root: &mut Root,
    window: &mut gpui::Window,
    cx: &mut gpui::Context<Root>,
) {
    let (empty, has_results) = match root.global_search.as_ref() {
        Some(state) => (state.query.is_empty(), !state.results.is_empty()),
        None => return,
    };
    if empty {
        return;
    }
    if !has_results {
        run_search(root, window, cx);
    }
    let confirm = root
        .global_search
        .as_ref()
        .map(|state| state.confirm_replace)
        .unwrap_or(false);
    if !confirm {
        if let Some(state) = root.global_search.as_mut() {
            let (matches, files) = replace_preview(&state.results);
            state.message = Some(format!(
                "预览：将替换 {matches} 处 / {files} 个文件（尚未写盘）；再次点击「全部替换」确认执行"
            ));
            state.confirm_replace = true;
        }
        cx.notify();
        return;
    }
    replace_all(root, window, cx);
}

/// 执行跨文件替换。
///
/// 安全策略：**已打开的文件**改内存缓冲（可撤销、不直接写盘），**未打开的文件**
/// 仅在严格 UTF-8 时原子写盘，非 UTF-8 / 写入失败则跳过并计数。
fn replace_all(root: &mut Root, window: &mut gpui::Window, cx: &mut gpui::Context<Root>) {
    let Some((query, replacement, opts)) = root.global_search.as_ref().map(|state| {
        (
            state.query.clone(),
            state.replacement.clone(),
            SearchOptions {
                case_sensitive: state.case_sensitive,
                whole_word: state.whole_word,
                use_regex: state.use_regex,
                preserve_case: state.preserve_case,
                scope: None,
            },
        )
    }) else {
        return;
    };
    if query.is_empty() {
        return;
    }
    let paths = collect_targets(&root.global_search.as_ref().unwrap().results);
    let mut replaced = 0usize;
    let mut changed_files = 0usize;
    let mut skipped = 0usize;
    for path in paths {
        if let Some(index) = root.tabs.find_path(&path) {
            let Some(editor) = root.tabs.get(index).map(|tab| tab.item.editor.clone()) else {
                continue;
            };
            let count = editor.update(cx, |editor, cx| {
                editor.replace_all_search(&query, &replacement, opts.clone(), cx)
            });
            if count > 0 {
                replaced += count;
                changed_files += 1;
            }
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            skipped += 1;
            continue;
        };
        let Ok(text) = std::str::from_utf8(&bytes) else {
            skipped += 1;
            continue;
        };
        let (new_text, count) = replace_in_text(text, &query, &replacement, &opts);
        if count == 0 {
            continue;
        }
        if crate::storage::save_atomic_bytes(&path, new_text.as_bytes()).is_ok() {
            replaced += count;
            changed_files += 1;
        } else {
            skipped += 1;
        }
    }
    if let Some(state) = root.global_search.as_mut() {
        state.confirm_replace = false;
        let skipped_note = if skipped > 0 {
            format!("；跳过 {skipped} 个（非 UTF-8 或写入失败）")
        } else {
            String::new()
        };
        state.message = Some(format!(
            "已替换 {replaced} 处 / {changed_files} 个文件{skipped_note}（已打开文件的改动在缓冲区，保存后生效）"
        ));
    }
    run_search(root, window, cx);
    cx.notify();
}

/// 替换预览：将被替换的（总匹配数, 涉及文件数）。
fn replace_preview(results: &[SearchHit]) -> (usize, usize) {
    let matches = results.iter().map(|hit| hit.matches.len()).sum();
    (matches, collect_targets(results).len())
}

/// 去重收集结果涉及的文件的路径（保持首次出现顺序）。
fn collect_targets(results: &[SearchHit]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    for hit in results {
        if seen.insert(hit.path.clone()) {
            out.push(hit.path.clone());
        }
    }
    out
}

/// 对一段文本按查询整体替换（供未打开文件使用，保留原换行 / BOM）。
fn replace_in_text(
    text: &str,
    query: &str,
    replacement: &str,
    opts: &SearchOptions,
) -> (String, usize) {
    let mut doc = TextDocument::new(text);
    let mut sel = Selection::collapsed(0);
    let mut hist = History::new();
    let count = nn_engine::replace_all_with_search(
        &mut doc,
        &mut sel,
        &mut hist,
        query,
        replacement,
        opts.clone(),
        std::time::Instant::now(),
    );
    (doc.text(), count)
}

/// 递归扫描工作区并收集每文件命中（同步、限量）。
fn search_workspace(root: &Path, query: &str, opts: &SearchOptions) -> Vec<SearchHit> {
    search_workspace_with(
        root,
        query,
        opts,
        None,
        None,
        &AtomicBool::new(false),
        |_, _| {},
    )
}

/// 逗号分隔的 glob 模式 → 匹配器；无有效模式返回 None（= 不过滤）。
fn build_globs(patterns: &str) -> Option<GlobSet> {
    let mut builder = GlobSetBuilder::new();
    let mut any = false;
    for pattern in patterns.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        if let Ok(glob) = Glob::new(pattern) {
            builder.add(glob);
            any = true;
        }
    }
    if any { builder.build().ok() } else { None }
}

/// 扫描工作区并匹配。
///
/// `cancel` 置位后立即返回已收集的部分结果；`on_progress(已扫描文件数, 命中条数)`
/// 每扫过一个文件回调一次（后台线程可据此节流上报）。
fn search_workspace_with(
    root: &Path,
    query: &str,
    opts: &SearchOptions,
    include: Option<&GlobSet>,
    exclude: Option<&GlobSet>,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(usize, usize),
) -> Vec<SearchHit> {
    let mut files = Vec::new();
    walk(root, 0, &mut files);
    files.sort();
    let mut results = Vec::new();
    let mut seen_files: HashSet<PathBuf> = HashSet::new();
    let mut scanned = 0usize;
    for path in files {
        if cancel.load(Ordering::Relaxed) || results.len() >= MAX_RESULTS {
            break;
        }
        if !seen_files.insert(path.clone()) {
            continue;
        }
        // include / exclude glob（相对工作区路径）。
        let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy();
        if let Some(include) = include
            && !include.is_match(rel.as_ref())
        {
            continue;
        }
        if let Some(exclude) = exclude
            && exclude.is_match(rel.as_ref())
        {
            continue;
        }
        scanned += 1;
        // 先上报再匹配：让 UI 的「已扫描 N 个文件」始终往前走，
        // 大文件匹配期间也能看到进度。
        on_progress(scanned, results.len());
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        if nn_core::is_binary(&bytes) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let doc = TextDocument::new(&text);
        let matches = nn_engine::find_all_with_search(&doc, query, opts.clone());
        if matches.is_empty() {
            continue;
        }
        collect_hits(&path, &text, &matches, &mut results);
    }
    results
}

fn collect_hits(path: &Path, text: &str, matches: &[Range<usize>], out: &mut Vec<SearchHit>) {
    // 按行分组：同一行的多个匹配归并为一条结果
    let mut by_line: Vec<(usize, Vec<Range<usize>>)> = Vec::new();
    for m in matches {
        let line = text[..m.start].matches('\n').count();
        match by_line.binary_search_by_key(&line, |(l, _)| *l) {
            Ok(index) => by_line[index].1.push(m.clone()),
            Err(index) => by_line.insert(index, (line, vec![m.clone()])),
        }
    }
    for (line, line_matches) in by_line {
        let start = line_start_offset(text, line).unwrap_or(0);
        let len = line_len(text, line);
        let line_text = text.get(start..start + len).unwrap_or_default().to_string();
        let local: Vec<Range<usize>> = line_matches
            .iter()
            .map(|m| (m.start.saturating_sub(start))..(m.end.saturating_sub(start)))
            .collect();
        out.push(SearchHit {
            path: path.to_path_buf(),
            line,
            line_text,
            matches: local,
        });
        if out.len() >= MAX_RESULTS {
            return;
        }
    }
}

fn line_start_offset(text: &str, line: usize) -> Option<usize> {
    text.lines()
        .nth(line)
        .map(|_| 0)
        .and_then(|_| text.match_indices('\n').nth(line).map(|(i, _)| i + 1))
        .or((line == 0).then_some(0))
}

fn line_len(text: &str, line: usize) -> usize {
    text.lines().nth(line).map(str::len).unwrap_or(0)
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

fn option_name(option: GlobalSearchOption) -> &'static str {
    match option {
        GlobalSearchOption::Case => "case",
        GlobalSearchOption::Word => "word",
        GlobalSearchOption::Regex => "regex",
        GlobalSearchOption::PreserveCase => "preserve-case",
    }
}

fn move_selection(current: usize, len: usize, delta: i32) -> usize {
    if len == 0 {
        return 0;
    }
    let len = len as i64;
    ((current as i64 + i64::from(delta)).rem_euclid(len)) as usize
}

/// 命中附近的文本片段（供渲染，跳过过长前缀）。
fn snippet(line_text: &str, first_match: Range<usize>) -> String {
    let context = SNIPPET_CONTEXT;
    if line_text.len() <= context * 2 {
        return line_text.trim().to_string();
    }
    let start = first_match.start.saturating_sub(context);
    // 对齐字符边界
    let start = line_text
        .char_indices()
        .map(|(i, _)| i)
        .find(|i| *i >= start)
        .unwrap_or(start);
    let end = (first_match.end + context).min(line_text.len());
    let end = line_text
        .char_indices()
        .rev()
        .map(|(i, _)| i)
        .find(|i| *i <= end)
        .unwrap_or(end);
    let mut snippet = line_text.get(start..end).unwrap_or_default().to_string();
    if start > 0 {
        snippet.insert(0, '…');
    }
    if end < line_text.len() {
        snippet.push('…');
    }
    snippet.trim().to_string()
}

// ---------------------------------------------------------------------------
// 渲染
// ---------------------------------------------------------------------------

pub(super) fn render(root: &Root, cx: &mut gpui::Context<Root>) -> Option<gpui::AnyElement> {
    let state = root.global_search.as_ref()?;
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
        let hint = if state.query.is_empty() {
            "输入关键字后 Enter 搜索"
        } else if state.progress.is_some() {
            "正在搜索…"
        } else {
            "没有匹配的结果"
        };
        rows = rows.child(
            gpui::div()
                .px_3()
                .py_2()
                .text_size(px(11.))
                .text_color(rgb(theme.muted))
                .child(hint),
        );
    }
    for visible in start..end {
        let Some(hit) = state
            .filtered
            .get(visible)
            .and_then(|index| state.results.get(*index))
        else {
            continue;
        };
        let selected = visible == state.selected;
        let file_name = hit
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let detail = root
            .sidebar
            .root()
            .and_then(|base| hit.path.strip_prefix(base).ok())
            .map(|relative| relative.display().to_string())
            .filter(|relative| *relative != file_name)
            .unwrap_or_else(|| {
                hit.path
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            });
        let snippet_text = snippet(&hit.line_text, hit.matches.first().cloned().unwrap_or(0..0));
        let match_count = hit.matches.len();
        rows = rows.child(
            gpui::div()
                .id(("gs-row", visible))
                .flex()
                .flex_col()
                .gap(px(2.))
                .px_3()
                .py_1()
                .bg(rgb(if selected {
                    theme.body_bg
                } else {
                    theme.surface
                }))
                .hover(|style| style.bg(rgb(theme.body_bg)))
                .border_l_2()
                .border_color(rgb(if selected { theme.blue } else { theme.surface }))
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                        select(root, visible, window, cx)
                    }),
                )
                .child(
                    gpui::div()
                        .flex()
                        .items_baseline()
                        .gap_2()
                        .child(
                            gpui::div()
                                .text_size(px(12.))
                                .text_color(rgb(if selected { theme.blue } else { theme.fg }))
                                .child(file_name),
                        )
                        .child(
                            gpui::div()
                                .flex_1()
                                .text_size(px(10.))
                                .text_color(rgb(theme.muted))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(format!("{}:{}", detail, hit.line + 1)),
                        )
                        .child(
                            gpui::div()
                                .text_size(px(10.))
                                .text_color(rgb(theme.muted))
                                .child(format!("{match_count} 处")),
                        ),
                )
                .child(
                    gpui::div()
                        .pl_2()
                        .text_size(px(11.))
                        .text_color(rgb(theme.muted))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(snippet_text),
                ),
        );
    }

    let option_row = |label: &'static str, active: bool, option: GlobalSearchOption| {
        let theme = root.theme;
        gpui::div()
            .id(option_name(option))
            .px_2()
            .py(px(2.))
            .rounded(px(3.))
            .text_size(px(11.))
            .text_color(rgb(if active { theme.blue } else { theme.muted }))
            .bg(rgb(if active { theme.body_bg } else { theme.surface }))
            .cursor(CursorStyle::PointingHand)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |root, _: &MouseDownEvent, _, cx| {
                    root.global_search_toggle_option(option, cx);
                }),
            )
            .child(label)
    };

    let card = gpui::div()
        .id("global-search")
        .key_context("GlobalSearch")
        .w(px(600.))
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
            gpui::div()
                .p_4()
                .flex()
                .flex_col()
                .gap_2()
                .child(state.input.clone())
                .child(
                    gpui::div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(gpui::div().flex_1().child(state.include_input.clone()))
                        .child(gpui::div().flex_1().child(state.exclude_input.clone())),
                )
                .child(
                    gpui::div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(gpui::div().flex_1().child(state.replace_input.clone()))
                        .child(
                            gpui::div()
                                .id("gs-replace-all")
                                .px_3()
                                .py_1()
                                .rounded(px(nn_ui::theme::RADIUS_ROW))
                                .border_1()
                                .border_color(rgb(theme.overlay))
                                .bg(rgb(if state.confirm_replace {
                                    theme.red
                                } else {
                                    theme.body_bg
                                }))
                                .text_size(px(12.))
                                .text_color(rgb(if state.confirm_replace {
                                    nn_ui::theme::on_accent(theme.red)
                                } else {
                                    theme.fg
                                }))
                                .cursor(CursorStyle::PointingHand)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|root, _: &MouseDownEvent, window, cx| {
                                        request_replace(root, window, cx)
                                    }),
                                )
                                .child(if state.confirm_replace {
                                    "确认替换"
                                } else {
                                    "全部替换"
                                }),
                        ),
                )
                .child(
                    gpui::div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(option_row(
                            "Aa",
                            state.case_sensitive,
                            GlobalSearchOption::Case,
                        ))
                        .child(option_row(
                            "全字",
                            state.whole_word,
                            GlobalSearchOption::Word,
                        ))
                        .child(option_row(".*", state.use_regex, GlobalSearchOption::Regex))
                        .child(option_row(
                            "保大小",
                            state.preserve_case,
                            GlobalSearchOption::PreserveCase,
                        ))
                        .child(
                            gpui::div()
                                .flex_1()
                                .text_size(px(10.))
                                .text_color(rgb(theme.muted))
                                .child(match state.progress {
                                    Some((scanned, hits)) => {
                                        format!("扫描中… {scanned} 个文件 / {hits} 处命中")
                                    }
                                    None => {
                                        format!("{total} 个文件命中 · Enter 搜索 / 打开 · Esc 关闭")
                                    }
                                }),
                        ),
                )
                .when(state.message.is_some(), |panel| {
                    panel.child(
                        gpui::div()
                            .text_size(px(10.))
                            .text_color(rgb(theme.blue))
                            .child(state.message.clone().unwrap_or_default()),
                    )
                }),
        )
        .child(gpui::div().h(px(1.)).bg(rgb(theme.overlay)))
        .child(gpui::div().max_h(px(320.)).overflow_hidden().child(rows));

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

    #[test]
    fn build_globs_ignores_invalid_patterns() {
        assert!(build_globs("").is_none());
        assert!(build_globs("[bad").is_none());
        assert!(build_globs("**/*.rs,[bad").is_some(), "有效模式仍生效");
    }

    #[test]
    fn replace_preview_counts_matches_and_files() {
        let hit = |path: &str, n: usize| SearchHit {
            path: PathBuf::from(path),
            line: 0,
            line_text: String::new(),
            matches: (0..n).map(|i| i..i + 1).collect(),
        };
        let results = vec![hit("a.rs", 2), hit("a.rs", 1), hit("b.rs", 3)];
        assert_eq!(replace_preview(&results), (6, 2));
    }

    #[test]
    fn include_and_exclude_globs_filter_files() {
        let dir = std::env::temp_dir().join(format!("nn-gs-glob-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.rs"), "foo here\n").unwrap();
        std::fs::write(dir.join("src/b.lock"), "foo here\n").unwrap();
        let opts = SearchOptions::default();

        let include = build_globs("**/*.rs").expect("include glob");
        let hits = search_workspace_with(
            &dir,
            "foo",
            &opts,
            Some(&include),
            None,
            &AtomicBool::new(false),
            |_, _| {},
        );
        assert!(!hits.is_empty());
        assert!(
            hits.iter()
                .all(|h| h.path.extension().is_some_and(|e| e == "rs"))
        );

        let exclude = build_globs("**/*.lock").expect("exclude glob");
        let hits = search_workspace_with(
            &dir,
            "foo",
            &opts,
            None,
            Some(&exclude),
            &AtomicBool::new(false),
            |_, _| {},
        );
        assert!(
            hits.iter()
                .all(|h| h.path.extension().is_none_or(|e| e != "lock"))
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn selection_wraps_both_directions() {
        assert_eq!(move_selection(0, 3, 1), 1);
        assert_eq!(move_selection(2, 3, 1), 0);
        assert_eq!(move_selection(0, 3, -1), 2);
        assert_eq!(move_selection(5, 0, 1), 0);
    }

    #[test]
    fn snippet_centers_on_match_and_elides() {
        let line = "前缀".repeat(40) + "命中" + &"后缀".repeat(40);
        let at = line.find("命中").unwrap();
        let s = snippet(&line, at..at + 6);
        assert!(s.contains("命中"));
        assert!(s.starts_with('…') && s.ends_with('…'));
        let short = snippet("abc 命中 def", 4..10);
        assert_eq!(short, "abc 命中 def", "短行不截断");
    }

    #[test]
    fn walk_skips_heavy_and_hidden() {
        let dir = std::env::temp_dir().join(format!("nextnote-gs-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/nested")).unwrap();
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(dir.join("README.md"), "hello\n").unwrap();
        std::fs::write(dir.join("target/junk.rs"), "").unwrap();
        std::fs::write(dir.join(".git/config"), "").unwrap();
        let mut files = Vec::new();
        walk(&dir, 0, &mut files);
        let names: Vec<String> = files
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert!(names.contains(&"main.rs".to_string()));
        assert!(names.contains(&"README.md".to_string()));
        assert!(!names.contains(&"junk.rs".to_string()));
        assert!(!names.iter().any(|n| n == "config"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_workspace_finds_matches_grouped_by_line() {
        let dir = std::env::temp_dir().join(format!("nextnote-gs-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "foo bar\nfoo\n").unwrap();
        std::fs::write(dir.join("b.txt"), "nothing here\n").unwrap();
        let opts = SearchOptions::default();
        let hits = search_workspace(&dir, "foo", &opts);
        assert_eq!(hits.len(), 2, "两行命中各一条");
        assert_eq!(hits[0].line, 0);
        assert_eq!(hits[0].matches.len(), 1);
        assert_eq!(hits[1].line, 1);
        // 大小写不敏感
        let opts = SearchOptions {
            case_sensitive: false,
            ..Default::default()
        };
        std::fs::write(dir.join("c.txt"), "FOO\n").unwrap();
        let hits = search_workspace(&dir, "foo", &opts);
        assert!(hits.iter().any(|hit| hit.path.ends_with("c.txt")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replace_in_text_preserves_crlf_and_counts() {
        let opts = SearchOptions::default();
        let (out, n) = replace_in_text("foo\r\nbar foo\r\n", "foo", "X", &opts);
        assert_eq!(n, 2);
        assert_eq!(out, "X\r\nbar X\r\n", "CRLF 原样保留");
        // 无匹配：原样返回、计数 0
        let (same, n) = replace_in_text("abc", "zzz", "X", &opts);
        assert_eq!((same.as_str(), n), ("abc", 0));
    }

    #[test]
    fn collect_targets_dedupes_preserving_order() {
        let hit = |path: &str, line: usize| SearchHit {
            path: PathBuf::from(path),
            line,
            line_text: String::new(),
            matches: Vec::new(),
        };
        let hits = vec![hit("/a", 0), hit("/b", 3), hit("/a", 7)];
        assert_eq!(
            collect_targets(&hits),
            vec![PathBuf::from("/a"), PathBuf::from("/b")]
        );
    }

    /// 取消标志置位后，扫描必须尽快返回已收集的部分结果，而不是跑完全部文件。
    #[test]
    fn cancelled_scan_stops_early_and_keeps_partial_results() {
        let dir = std::env::temp_dir().join(format!("nextnote-gs-cancel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for index in 0..40 {
            std::fs::write(dir.join(format!("f{index}.txt")), "foo\n").unwrap();
        }
        let opts = SearchOptions::default();

        // 取消标志提前置位：应立即返回（不保证有结果，但不能卡住）
        let cancel = AtomicBool::new(true);
        let mut reported = 0usize;
        let hits = search_workspace_with(&dir, "foo", &opts, None, None, &cancel, |scanned, _| {
            reported = scanned;
        });
        assert!(hits.is_empty(), "取消后不应继续收集结果");
        assert_eq!(reported, 0, "取消后不应再有进度上报");

        // 未取消：跑完并上报进度
        let cancel = AtomicBool::new(false);
        let mut last_scanned = 0usize;
        let hits = search_workspace_with(&dir, "foo", &opts, None, None, &cancel, |scanned, _| {
            last_scanned = scanned;
        });
        assert_eq!(hits.len(), 40, "40 个文件各一行命中");
        assert_eq!(last_scanned, 40, "进度应覆盖全部扫描文件");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
