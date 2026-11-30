//! NextNote 主程序。
//!
//! 当前形态：单窗口 + 多标签（每个标签一个 `nn-ui::CodeEditor` 实体）。
//!
//! 分层原则（继承 nextmd 的 EditorEvent 协议）：UI 不落盘——编辑器只发
//! `Changed` / `Save` 事件，文件 IO、自动保存、崩溃恢复全部在本层。
//!
//! 保存链路（继承 nextmd storage.rs）：
//! * 显式保存 / 自动保存都走**原子写**（临时文件 → fsync → rename）
//! * 每个标签各自防抖自动保存（有路径的文件）；无路径文件只标脏，
//!   首次保存走平台「另存为」对话框
//! * 每次自动保存同步写**崩溃恢复快照**；保存成功后清除（仅清对应快照）
//! * 启动时若存在恢复快照且比原文件新 → 状态栏提示（M1 补恢复对话框）
//!
//! 标签：顺序 / 路径 / 活动索引由 `nextnote::tabs::TabSet` 管理（headless
//! 可测），本文件只负责实体生命周期、焦点与持久化编排。

mod selftest;
mod single_instance;
mod watcher;

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, AppContext, Application, Bounds, Context, CursorStyle, Entity,
    KeyBinding, MouseButton, MouseDownEvent, PathPromptOptions, Task, TitlebarOptions, Window,
    WindowBounds, WindowOptions, actions, prelude::*, px, rgb, size,
};
use nextnote::settings::Settings;
use nextnote::storage::{self, SessionState};
use nextnote::tabs::TabSet;
use nn_core::{
    EncodingId, LineEnding, TextDocument, decode, detect_language, detect_line_ending, is_binary,
    normalize_to_lf,
};
use nn_ui::{CodeEditor, DocumentMeta, EditorEvent, EditorPrefs, Theme};

actions!(tabs, [NewTab, OpenTab, CloseTab, NextTab, PrevTab, SaveAs]);

/// 一个已打开文档的内存表示（读盘结果）。
struct LoadedFile {
    doc: TextDocument,
    meta: DocumentMeta,
    warning: Option<String>,
}

/// 单个标签：编辑器实体 + 自己的防抖自动保存任务。
struct Tab {
    /// 稳定 id：事件订阅闭包里用它找回标签（索引会因关闭而移动）。
    id: u64,
    editor: Entity<CodeEditor>,
    autosave_task: Option<Task<()>>,
}

/// 等待「另存为」结果的标签。
struct PendingSaveAs {
    tab_id: u64,
    /// 另存为成功后是否关闭该标签（关闭脏的未命名标签时）。
    close_after: bool,
}

/// 窗口根视图：标签集合 + 应用级编排（自动保存任务 / 会话 / 对话框）。
struct Root {
    tabs: TabSet<Tab>,
    next_id: u64,
    /// 运行时设置（设置窗口 M1 接入；当前只有编辑器偏好被取用）。
    #[allow(dead_code)]
    settings: Settings,
    prefs: EditorPrefs,
    theme: Theme,
    show_line_numbers: bool,
    autosave_delay: Duration,
    /// 窗口句柄：异步回调（保存 / 打开对话框）里重新聚焦活动标签用。
    window: Option<AnyWindowHandle>,
    /// 正在等待结果的另存为；同一时间只允许一个对话框。
    save_as: Option<PendingSaveAs>,
    /// 打开文件对话框是否在等待结果（防重复弹窗）。
    open_dialog_active: bool,
    /// 真实窗口自测模式：不写最近文件 / 会话（不污染用户数据）。
    selftest: bool,
}

fn main() {
    let args: Vec<PathBuf> = std::env::args().skip(1).map(PathBuf::from).collect();

    Application::new().run(move |cx: &mut App| {
        // 启动顺序骨架继承 nextmd：监视器 → 单实例 → 设置 → 键位 → 开窗
        watcher::init();
        if !single_instance::acquire() {
            eprintln!("NextNote 已在运行（锁文件占用），本次启动退出");
            return;
        }
        let settings = Settings::load();

        cx.bind_keys(nn_ui::editor::keybindings());
        cx.bind_keys(app_keybindings());

        let selftest = std::env::var_os("NN_SELFTEST").is_some();
        let session = (!selftest && settings.restore_session)
            .then(storage::load_session)
            .flatten();
        let (initial_tabs, initial_active) = initial_tabs(&args, session.as_ref(), selftest);

        let appearance = cx.window_appearance();
        let mode = nn_ui::theme::ThemeMode::from_name(&settings.theme_mode);
        let theme = nn_ui::theme::theme_for_ids(
            &settings.theme_id_dark,
            &settings.theme_id_light,
            mode,
            appearance,
        );
        let (width, height) = session
            .as_ref()
            .map(|s| {
                let (w, h, _) = s.sanitized_window_geometry();
                (w, h)
            })
            .unwrap_or((1100., 760.));
        let bounds = Bounds::centered(None, size(px(width), px(height)), cx);

        let prefs = editor_prefs(&settings);
        let show_line_numbers = settings.show_line_numbers;
        let autosave_delay = Duration::from_millis(settings.autosave_delay_ms.max(100));

        let root_settings = settings.clone();
        let root_prefs = prefs.clone();
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("NextNote".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                move |window, cx| {
                    let root = cx.new(|_| Root {
                        tabs: TabSet::new(),
                        next_id: 1,
                        settings: root_settings,
                        prefs: root_prefs,
                        theme,
                        show_line_numbers,
                        autosave_delay,
                        window: None,
                        save_as: None,
                        open_dialog_active: false,
                        selftest,
                    });
                    // Root 实体创建之后再建标签并订阅事件（§4.3：在实体构造
                    // 闭包里订阅会绑到尚不存在的实体上而静默失效）。
                    root.update(cx, |root, cx| {
                        root.open_initial(initial_tabs, initial_active, cx)
                    });
                    if let Some(editor) = root.read(cx).active_editor() {
                        editor.read(cx).focus(window);
                    }
                    let title = root.read(cx).window_title(cx);
                    window.set_window_title(&title);
                    root
                },
            )
            .unwrap();

        let any: AnyWindowHandle = window.into();
        let root_entity = window
            .update(cx, |root, _, cx| {
                root.window = Some(any);
                cx.entity()
            })
            .unwrap();

        // 关窗：同步保存会话（打开的文件、光标 / 滚动、窗口几何）
        let close_root = root_entity.clone();
        window
            .update(cx, |_, win, cx| {
                win.on_window_should_close(cx, move |win, cx| {
                    let size_opt: Option<(f32, f32)> = match win.window_bounds() {
                        WindowBounds::Windowed(b) => {
                            Some((f32::from(b.size.width), f32::from(b.size.height)))
                        }
                        _ => None,
                    };
                    close_root.update(cx, |root, cx| {
                        let (width, height) = size_opt.unzip();
                        root.save_session(width, height, cx)
                    });
                    true
                });
            })
            .unwrap();

        // 截图模式：打开文件后直接打开查找面板并填入查询（供视觉验证）
        if let Ok(query) = std::env::var("NN_FIND")
            && let Some(editor) = window
                .update(cx, |root, _, _| root.active_editor())
                .unwrap()
        {
            editor.update(cx, |editor, cx| {
                editor.open_search(cx);
                editor.set_search_query(&query, cx);
            });
        }

        // 自测模式：在真实 Wayland/X11 窗口里跑按键序列，验证"按键 → 文档变化"
        // 的完整链路（含输入处理器注册、焦点、keymap）。结果写入文件后退出。
        if selftest {
            let report_path =
                std::env::var("NN_SELFTEST").unwrap_or_else(|_| "/tmp/nn-selftest.txt".into());
            selftest::run(window, root_entity.clone(), report_path, cx);
        }
    });
}

/// 应用级键位（上下文 `Root`，编辑器聚焦时作为祖先上下文同样生效）。
fn app_keybindings() -> Vec<KeyBinding> {
    const C: Option<&str> = Some("Root");
    vec![
        KeyBinding::new("secondary-n", NewTab, C),
        KeyBinding::new("secondary-o", OpenTab, C),
        KeyBinding::new("secondary-w", CloseTab, C),
        KeyBinding::new("secondary-tab", NextTab, C),
        KeyBinding::new("secondary-shift-tab", PrevTab, C),
        KeyBinding::new("secondary-shift-s", SaveAs, C),
    ]
}

/// 启动时要打开的标签（读盘结果 + 待恢复视图位置）。
struct InitialTab {
    loaded: LoadedFile,
    /// (行, 列, 首个可见行)，均 0 起。
    view: Option<(usize, usize, usize)>,
}

/// 决定启动时打开哪些标签：自测 → CLI 路径 → 会话 → 演示文本。
fn initial_tabs(
    args: &[PathBuf],
    session: Option<&SessionState>,
    selftest: bool,
) -> (Vec<InitialTab>, usize) {
    if selftest {
        return (vec![InitialTab::plain(blank_file())], 0);
    }
    if !args.is_empty() {
        let mut tabs = Vec::new();
        for path in args {
            match load_path(path) {
                Ok(loaded) => tabs.push(InitialTab::plain(loaded)),
                Err(err) => eprintln!("读取失败 {path:?}: {err}"),
            }
        }
        if !tabs.is_empty() {
            return (tabs, 0);
        }
        return (vec![InitialTab::plain(demo())], 0);
    }
    if let Some(session) = session {
        let entries = session.restore_entries();
        let active = session
            .active_tab_index()
            .min(entries.len().saturating_sub(1));
        let mut tabs = Vec::new();
        for (path, view) in entries {
            match load_path(&path) {
                Ok(loaded) => tabs.push(InitialTab {
                    loaded,
                    view: Some(view),
                }),
                Err(err) => eprintln!("恢复失败 {path:?}: {err}"),
            }
        }
        if !tabs.is_empty() {
            let active = active.min(tabs.len() - 1);
            return (tabs, active);
        }
    }
    (vec![InitialTab::plain(demo())], 0)
}

impl InitialTab {
    fn plain(loaded: LoadedFile) -> Self {
        Self { loaded, view: None }
    }
}

/// Settings → 编辑器偏好。
fn editor_prefs(settings: &Settings) -> EditorPrefs {
    EditorPrefs {
        font_family: settings.font_family.clone(),
        font_size: settings.font_size,
        line_height: settings.line_height,
        tab_width: settings.tab_width,
        insert_spaces: settings.insert_spaces,
    }
}

/// 启动时的恢复快照提示（快照存在即提示；M1 补"恢复/丢弃"对话框）。
fn recovery_hint() -> Option<String> {
    let recovery = storage::load_recovery()?;
    Some(match recovery.doc_path {
        Some(path) => format!("检测到未保存的恢复快照：{}", path.display()),
        None => "检测到未保存的恢复快照".to_string(),
    })
}

/// 保存成功后清理恢复快照：只清本文档的（多标签下别的标签可能刚写过）。
fn clear_recovery_for(path: &Path, was_untitled: bool) {
    let matches = storage::load_recovery().is_some_and(|r| {
        r.doc_path.as_deref() == Some(path) || (was_untitled && r.doc_path.is_none())
    });
    if matches {
        storage::clear_recovery();
    }
}

impl Root {
    // ---- 标签生命周期 ----

    fn active_editor(&self) -> Option<Entity<CodeEditor>> {
        self.tabs.active_item().map(|tab| tab.editor.clone())
    }

    fn tab_index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|entry| entry.item.id == id)
    }

    /// 创建编辑器实体并订阅其事件（调用方负责放进 `TabSet`）。
    fn make_tab(&mut self, loaded: LoadedFile, cx: &mut Context<Self>) -> Tab {
        let id = self.next_id;
        self.next_id += 1;
        let LoadedFile { doc, meta, warning } = loaded;
        let theme = self.theme;
        let prefs = self.prefs.clone();
        let show_line_numbers = self.show_line_numbers;
        let editor = cx.new(|cx| {
            let mut editor = CodeEditor::new(doc, meta, theme, cx);
            editor.set_prefs(prefs, cx);
            editor.set_show_line_numbers(show_line_numbers, cx);
            if let Some(warning) = warning {
                editor.set_status(warning, cx);
            }
            editor
        });
        cx.subscribe(
            &editor,
            move |root: &mut Root, _editor, event: &EditorEvent, cx| {
                root.on_editor_event(id, event, cx);
            },
        )
        .detach();
        Tab {
            id,
            editor,
            autosave_task: None,
        }
    }

    /// 启动装载：按顺序建标签、恢复视图位置，最后激活指定标签。
    fn open_initial(&mut self, tabs: Vec<InitialTab>, active: usize, cx: &mut Context<Self>) {
        for item in tabs {
            if let Some(path) = item.loaded.meta.path.clone()
                && let Some(index) = self.tabs.find_path(&path)
            {
                self.tabs.activate(index);
                continue;
            }
            let tab = self.make_tab(item.loaded, cx);
            if let Some((line, col, scroll)) = item.view {
                tab.editor.update(cx, |editor, cx| {
                    editor.restore_cursor(line, col, cx);
                    editor.set_scroll_line(scroll, cx);
                });
            }
            let path = tab.editor.read(cx).meta().path.clone();
            self.tabs.push(path, tab);
        }
        if self.tabs.is_empty() {
            self.push_untitled(cx);
        } else {
            self.tabs.activate(active);
        }
        if let Some(editor) = self.active_editor()
            && let Some(hint) = recovery_hint()
        {
            editor.update(cx, |editor, cx| editor.set_status(hint, cx));
        }
    }

    /// 新增未命名标签并激活，返回其 id。
    fn push_untitled(&mut self, cx: &mut Context<Self>) -> u64 {
        let tab = self.make_tab(blank_file(), cx);
        let id = tab.id;
        self.tabs.push(None, tab);
        id
    }

    /// 打开路径：已打开则聚焦；读盘失败只报状态，不建标签。
    fn open_path(&mut self, path: PathBuf, cx: &mut Context<Self>) -> bool {
        if let Some(index) = self.tabs.find_path(&path) {
            self.tabs.activate(index);
            return true;
        }
        match load_path(&path) {
            Ok(loaded) => {
                let tab = self.make_tab(loaded, cx);
                self.tabs.push(Some(path.clone()), tab);
                if !self.selftest {
                    let _ = storage::push_recent(&path);
                }
                true
            }
            Err(err) => {
                if let Some(editor) = self.active_editor() {
                    editor.update(cx, |editor, cx| {
                        editor.set_status(format!("打开失败：{err}"), cx)
                    });
                }
                false
            }
        }
    }

    fn activate_index(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.activate(index) {
            self.focus_active(window, cx);
            self.sync_window_title(window, cx);
            cx.notify();
        }
    }

    fn activate_relative(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.activate_relative(delta) {
            self.focus_active(window, cx);
            self.sync_window_title(window, cx);
            cx.notify();
        }
    }

    fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.push_untitled(cx);
        self.focus_active(window, cx);
        self.sync_window_title(window, cx);
        cx.notify();
    }

    /// 关闭标签；脏的未命名标签先走另存为。返回关闭后的活动编辑器。
    ///
    /// 不接触 `Window`：异步对话框回调里只能拿到 `AnyView`，焦点与标题由
    /// 调用方用窗口句柄处理。
    fn close_tab_by_id(&mut self, id: u64, cx: &mut Context<Self>) -> Option<Entity<CodeEditor>> {
        let index = self.tab_index(id)?;
        if let Some(entry) = self.tabs.get_mut(index) {
            entry.item.autosave_task = None;
        }
        let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
        let (dirty, path, empty) = {
            let e = editor.read(cx);
            (
                e.is_dirty(),
                e.meta().path.clone(),
                e.text().trim().is_empty(),
            )
        };
        if dirty && path.is_none() && !empty {
            // 未命名且非空：先另存为，成功后再关闭（取消则保留标签）
            self.start_save_as(id, true, cx);
            return None;
        }
        if let Some(path) = path
            && dirty
            && !self.write_editor(&editor, &path, false, cx)
        {
            return None; // 写盘失败不关闭，避免丢内容
        }
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.push_untitled(cx);
        }
        cx.notify();
        self.active_editor()
    }

    fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.tabs.active_item().map(|tab| tab.id) else {
            return;
        };
        if let Some(editor) = self.close_tab_by_id(id, cx) {
            editor.read(cx).focus(window);
            self.sync_window_title(window, cx);
        }
    }

    fn focus_active(&self, window: &mut Window, cx: &App) {
        if let Some(editor) = self.active_editor() {
            // 切回的标签可能因窗口尺寸变化让光标落在视口外
            editor.read(cx).ensure_cursor_visible();
            editor.read(cx).focus(window);
        }
    }

    fn sync_window_title(&self, window: &mut Window, cx: &App) {
        let title = self.window_title(cx);
        window.set_window_title(&title);
    }

    fn window_title(&self, cx: &App) -> String {
        let title = match self.tabs.active() {
            Some(entry) => tab_title(entry.path.as_deref(), entry.item.editor.read(cx).is_dirty()),
            None => "新文件".to_string(),
        };
        format!("NextNote · {title}")
    }

    // ---- 编辑事件 / 保存 ----

    fn on_editor_event(&mut self, tab_id: u64, event: &EditorEvent, cx: &mut Context<Self>) {
        match event {
            EditorEvent::Changed => {
                self.schedule_autosave(tab_id, cx);
                cx.notify(); // 标签栏的脏标记 / 标题
            }
            EditorEvent::Save => self.save_tab(tab_id, cx),
        }
    }

    /// 显式保存；未关联文件时打开「另存为」。
    fn save_tab(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(index) = self.tab_index(tab_id) else {
            return;
        };
        if let Some(entry) = self.tabs.get_mut(index) {
            entry.item.autosave_task = None;
        }
        let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
        match editor.read(cx).meta().path.clone() {
            Some(path) => {
                self.write_editor(&editor, &path, false, cx);
            }
            None => {
                editor.update(cx, |editor, cx| {
                    editor.set_status("未关联文件：正在另存为…", cx)
                });
                self.start_save_as(tab_id, false, cx);
            }
        }
    }

    /// 原子写盘 + 清脏 + 清快照；返回是否成功。
    fn write_editor(
        &mut self,
        editor: &Entity<CodeEditor>,
        path: &Path,
        was_untitled: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let bytes = editor.read(cx).bytes_for_save();
        match storage::save_atomic_bytes(path, &bytes) {
            Ok(()) => {
                watcher::note_self_write();
                clear_recovery_for(path, was_untitled);
                if !self.selftest {
                    let _ = storage::push_recent(path);
                }
                editor.update(cx, |editor, cx| {
                    editor.clear_dirty();
                    editor.set_status("已保存", cx);
                });
                cx.notify();
                true
            }
            Err(err) => {
                editor.update(cx, |editor, cx| {
                    editor.set_status(format!("保存失败：{err}"), cx)
                });
                false
            }
        }
    }

    /// 编辑后安排自动保存（防抖）；同时立刻写崩溃恢复快照。
    fn schedule_autosave(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(index) = self.tab_index(tab_id) else {
            return;
        };
        let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
        let (path, text) = {
            let e = editor.read(cx);
            (e.meta().path.clone(), e.text())
        };
        // 恢复快照同步写（保证非正常退出不丢内容；无路径文档也写）
        let _ = storage::write_recovery(path.as_deref(), &text);
        if path.is_none() {
            if let Some(entry) = self.tabs.get_mut(index) {
                entry.item.autosave_task = None;
            }
            return; // 无路径文件不自动保存
        }
        let delay = self.autosave_delay;
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |root, cx| root.autosave_now(tab_id, cx))
                .ok();
        });
        if let Some(entry) = self.tabs.get_mut(index) {
            entry.item.autosave_task = Some(task);
        }
    }

    /// 防抖到点：若已脏则原子写。
    fn autosave_now(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(index) = self.tab_index(tab_id) else {
            return;
        };
        if let Some(entry) = self.tabs.get_mut(index) {
            entry.item.autosave_task = None;
        }
        let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
        let (dirty, path) = {
            let e = editor.read(cx);
            (e.is_dirty(), e.meta().path.clone())
        };
        // 重新读路径：等待期间可能「另存为」换了目标文件，不能写回旧路径
        let Some(path) = path else {
            return;
        };
        if !dirty {
            return;
        }
        let bytes = editor.read(cx).bytes_for_save();
        match storage::save_atomic_bytes(&path, &bytes) {
            Ok(()) => {
                watcher::note_self_write();
                clear_recovery_for(&path, false);
                editor.update(cx, |editor, cx| {
                    editor.clear_dirty();
                    editor.set_status("已自动保存", cx);
                });
                cx.notify();
            }
            Err(err) => editor.update(cx, |editor, cx| {
                editor.set_status(format!("自动保存失败：{err}"), cx)
            }),
        }
    }

    // ---- 文件对话框 ----

    /// 打开平台文件选择器，选中的路径各开一个标签（已打开的去重聚焦）。
    fn prompt_open(&mut self, cx: &mut Context<Self>) {
        if self.open_dialog_active {
            return;
        }
        self.open_dialog_active = true;
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("打开".into()),
        });
        let window = self.window;
        cx.spawn(async move |this, cx| {
            let (paths, error) = match receiver.await {
                Ok(Ok(Some(paths))) => (paths, None),
                Ok(Ok(None)) => (Vec::new(), None),
                Ok(Err(err)) => (Vec::new(), Some(format!("文件选择器不可用：{err}"))),
                Err(_) => (Vec::new(), None),
            };
            let outcome = this
                .update(cx, |root, cx| {
                    root.open_dialog_active = false;
                    if let Some(error) = error
                        && let Some(editor) = root.active_editor()
                    {
                        editor.update(cx, |editor, cx| editor.set_status(error.clone(), cx));
                    }
                    for path in paths {
                        root.open_path(path, cx);
                    }
                    cx.notify();
                    root.active_editor()
                        .map(|editor| (editor, root.window_title(cx)))
                })
                .ok()
                .flatten();
            if let (Some(handle), Some((editor, title))) = (window, outcome) {
                let _ = handle.update(cx, |_, window, cx| {
                    editor.read(cx).focus(window);
                    window.set_window_title(&title);
                });
            }
        })
        .detach();
    }

    /// 另存为：成功后关联路径并写盘；`close_after` 用于关闭脏的未命名标签。
    fn start_save_as(&mut self, tab_id: u64, close_after: bool, cx: &mut Context<Self>) {
        if self.save_as.is_some() {
            return;
        }
        let Some(index) = self.tab_index(tab_id) else {
            return;
        };
        let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
        let current = editor.read(cx).meta().path.clone();
        let dir = current
            .as_ref()
            .and_then(|path| path.parent())
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let suggested = current
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "未命名.txt".to_string());
        let receiver = cx.prompt_for_new_path(&dir, Some(&suggested));
        let window = self.window;
        self.save_as = Some(PendingSaveAs {
            tab_id,
            close_after,
        });
        cx.spawn(async move |this, cx| {
            let (path, error) = match receiver.await {
                Ok(Ok(path)) => (path, None),
                Ok(Err(err)) => (None, Some(format!("另存为不可用：{err}"))),
                Err(_) => (None, None),
            };
            let outcome = this
                .update(cx, |root, cx| {
                    let close = root.finish_save_as(tab_id, path, error, cx);
                    close.then(|| {
                        let editor = root.close_tab_by_id(tab_id, cx);
                        editor.map(|editor| (editor, root.window_title(cx)))
                    })
                })
                .ok()
                .flatten()
                .flatten();
            if let (Some(handle), Some((editor, title))) = (window, outcome) {
                let _ = handle.update(cx, |_, window, cx| {
                    editor.read(cx).focus(window);
                    window.set_window_title(&title);
                });
            }
        })
        .detach();
    }

    /// 另存为结果落地；返回是否需要在关闭逻辑里继续关掉该标签。
    fn finish_save_as(
        &mut self,
        tab_id: u64,
        path: Option<PathBuf>,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self
            .save_as
            .as_ref()
            .is_some_and(|pending| pending.tab_id == tab_id)
        {
            return false;
        }
        let pending = self.save_as.take().expect("刚校验过");
        if let Some(error) = error {
            if let Some(index) = self.tab_index(tab_id) {
                let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
                editor.update(cx, |editor, cx| editor.set_status(error, cx));
            }
            return false;
        }
        let Some(path) = path else {
            return false; // 用户取消
        };
        let Some(index) = self.tab_index(tab_id) else {
            return false;
        };
        let editor = self.tabs.get(index).expect("刚校验过").item.editor.clone();
        let was_untitled = editor.read(cx).meta().path.is_none();
        editor.update(cx, |editor, cx| editor.set_path(path.clone(), cx));
        if let Some(entry) = self.tabs.get_mut(index) {
            entry.path = Some(path.clone());
        }
        let saved = self.write_editor(&editor, &path, was_untitled, cx);
        cx.notify();
        saved && pending.close_after
    }

    // ---- 会话 ----

    /// 关窗前同步保存会话（标签、光标、滚动位置、窗口几何）。
    /// 最大化 / 全屏时不保存几何（下次仍按普通窗口尺寸打开）。
    fn save_session(&self, width: Option<f32>, height: Option<f32>, cx: &mut Context<Self>) {
        if self.selftest {
            return; // 自测不覆盖用户会话
        }
        let views: Vec<nextnote::storage::TabView> = self
            .tabs
            .iter()
            .map(|entry| {
                let e = entry.item.editor.read(cx);
                let (line, col) = e.line_col(); // 1 起 → 存 0 起
                (
                    e.meta().path.clone(),
                    (
                        line.saturating_sub(1),
                        col.saturating_sub(1),
                        e.scroll_line(),
                    ),
                )
            })
            .collect();
        let mut session = SessionState::from_open_tabs(&views, self.tabs.active_index());
        session.window = width
            .zip(height)
            .map(|(width, height)| nextnote::storage::WindowState {
                width,
                height,
                x: None,
                y: None,
            });
        let _ = storage::save_session(&session);
    }

    // ---- 标签栏 ----

    fn render_tab_strip(&self, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let active = self.tabs.active_index();
        let mut strip = gpui::div()
            .flex()
            .items_center()
            .h(px(32.))
            .bg(rgb(theme.surface))
            .border_b_1()
            .border_color(rgb(theme.overlay))
            .overflow_hidden();

        for (index, entry) in self.tabs.iter().enumerate() {
            let is_active = index == active;
            let dirty = entry.item.editor.read(cx).is_dirty();
            let title = tab_title(entry.item.editor.read(cx).meta().path.as_deref(), dirty);
            let tab_id = entry.item.id;
            strip = strip.child(
                gpui::div()
                    .id(("tab", index))
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_3()
                    .h_full()
                    .flex_shrink_0()
                    .bg(rgb(if is_active {
                        theme.body_bg
                    } else {
                        theme.surface
                    }))
                    .border_color(rgb(theme.blue))
                    .when(is_active, |tab| tab.border_t_2())
                    .text_size(px(12.))
                    .cursor(CursorStyle::PointingHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                            root.activate_index(index, window, cx)
                        }),
                    )
                    .child(gpui::div().size(px(6.)).rounded(px(3.)).bg(if dirty {
                        rgb(theme.blue).into()
                    } else {
                        gpui::transparent_black()
                    }))
                    .child(
                        gpui::div()
                            .max_w(px(200.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(rgb(if is_active { theme.fg } else { theme.muted }))
                            .child(title),
                    )
                    .child(
                        gpui::div()
                            .id(("tab-close", index))
                            .ml_1()
                            .px_1()
                            .text_color(rgb(theme.muted))
                            .cursor(CursorStyle::PointingHand)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    if let Some(editor) = root.close_tab_by_id(tab_id, cx) {
                                        editor.read(cx).focus(window);
                                        root.sync_window_title(window, cx);
                                    }
                                }),
                            )
                            .child("×"),
                    ),
            );
        }

        strip.child(
            gpui::div()
                .id("tab-new")
                .px_3()
                .h_full()
                .flex()
                .items_center()
                .text_size(px(14.))
                .text_color(rgb(theme.muted))
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|root, _: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        root.new_tab(window, cx);
                    }),
                )
                .child("+"),
        )
    }
}

/// 标签标题：文件名；无路径为「未命名」。
fn tab_title(path: Option<&Path>, dirty: bool) -> String {
    let name = path
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "未命名".to_string());
    if dirty { format!("{name} *") } else { name }
}

impl gpui::Render for Root {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        let active = self.active_editor();
        let strip = self.render_tab_strip(cx);
        gpui::div()
            .size_full()
            .flex()
            .flex_col()
            .key_context("Root")
            .on_action(cx.listener(Self::on_new_tab))
            .on_action(cx.listener(Self::on_open_tab))
            .on_action(cx.listener(Self::on_close_tab))
            .on_action(cx.listener(Self::on_next_tab))
            .on_action(cx.listener(Self::on_prev_tab))
            .on_action(cx.listener(Self::on_save_as))
            .child(strip)
            .child(gpui::div().flex_1().min_h(px(0.)).children(active))
    }
}

impl Root {
    // ---- 键位处理 ----

    fn on_new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<Self>) {
        self.new_tab(window, cx);
    }

    fn on_open_tab(&mut self, _: &OpenTab, _: &mut Window, cx: &mut Context<Self>) {
        self.prompt_open(cx);
    }

    fn on_close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        self.close_active(window, cx);
    }

    fn on_next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        self.activate_relative(1, window, cx);
    }

    fn on_prev_tab(&mut self, _: &PrevTab, window: &mut Window, cx: &mut Context<Self>) {
        self.activate_relative(-1, window, cx);
    }

    fn on_save_as(&mut self, _: &SaveAs, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.tabs.active_item().map(|tab| tab.id) {
            self.start_save_as(id, false, cx);
        }
    }
}

impl Root {
    /// 供自测使用：标签数量与活动索引。
    fn tab_state(&self) -> (usize, usize) {
        (self.tabs.len(), self.tabs.active_index())
    }
}

/// 读取源文件，产出内存文档与元信息。
/// 编码链路：BOM → UTF-8 严格校验 → chardetng 嗅探（nn-core::decode）。
fn load_path(path: &Path) -> Result<LoadedFile, String> {
    let bytes = std::fs::read(path).map_err(|err| err.to_string())?;
    let mut warning = None;
    if is_binary(&bytes) {
        warning = Some("疑似二进制文件，以文本模式打开".to_string());
    }
    let decoded = decode(&bytes);
    if decoded.had_errors {
        warning = Some(format!(
            "按 {} 解码存在非法字节，可在状态栏手动指定编码",
            decoded.encoding.label()
        ));
    }
    let eol = detect_line_ending(&decoded.text);
    let normalized = normalize_to_lf(&decoded.text);
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let language = detect_language(
        &file_name,
        &normalized.chars().take(4096).collect::<String>(),
    );
    Ok(LoadedFile {
        doc: TextDocument::new(&normalized),
        meta: DocumentMeta {
            path: Some(path.to_path_buf()),
            encoding: decoded.encoding,
            eol,
            language,
        },
        warning,
    })
}

/// 未命名文档（空白）。
fn blank_file() -> LoadedFile {
    LoadedFile {
        doc: TextDocument::new(""),
        meta: DocumentMeta {
            path: None,
            encoding: EncodingId::Utf8,
            eol: LineEnding::Lf,
            language: detect_language("未命名.txt", ""),
        },
        warning: None,
    }
}

/// 内置演示文本（中文注释 + Rust 代码，供高亮与 IME 验证）。
fn demo() -> LoadedFile {
    let text = "// NextNote 演示文本\n// 用 fcitx5 在这里输入中文验证 IME；Ctrl+Z 撤销、Ctrl+Y 重做、Ctrl+F 查找。\n// Ctrl+N 新建标签、Ctrl+W 关闭、Ctrl+Tab 切换。\n\nfn main() {\n    let msg = \"你好，世界\";\n    let numbers = vec![1, 2, 3];\n    for n in numbers {\n        println!(\"{msg} {n}\");\n    }\n}\n\nstruct Point {\n    x: f64,\n    y: f64,\n}\n";
    LoadedFile {
        doc: TextDocument::new(text),
        meta: DocumentMeta {
            path: None,
            encoding: EncodingId::Utf8,
            eol: LineEnding::Lf,
            language: detect_language("demo.rs", text),
        },
        warning: None,
    }
}
