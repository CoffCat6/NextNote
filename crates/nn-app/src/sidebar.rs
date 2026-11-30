//! 文件树侧栏：工作区目录的懒加载树、展开 / 收起、点击打开文件。
//!
//! 只做导航与展示；文件 IO 在 app 层完成（打开文件走 `Root::open_path`）。
//! 目录内容按需读取并缓存，展开状态与缓存都放在 `SidebarState` 里。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::{
    CursorStyle, MouseButton, MouseDownEvent, PathPromptOptions, ScrollHandle, prelude::*, px, rgb,
};

use crate::Root;

const SIDEBAR_WIDTH: f32 = 236.0;
const ROW_HEIGHT: f32 = 22.0;

pub(super) struct SidebarState {
    root: PathBuf,
    expanded: HashSet<PathBuf>,
    dirs: HashMap<PathBuf, Vec<Entry>>,
    scroll: ScrollHandle,
}

#[derive(Debug, Clone)]
struct Entry {
    path: PathBuf,
    name: String,
    is_dir: bool,
    hidden: bool,
}

#[derive(Debug, Clone)]
struct Row {
    path: PathBuf,
    name: String,
    is_dir: bool,
    depth: usize,
    hidden: bool,
}

impl SidebarState {
    pub(super) fn new(root: PathBuf) -> Self {
        let mut state = Self {
            root,
            expanded: HashSet::new(),
            dirs: HashMap::new(),
            scroll: ScrollHandle::new(),
        };
        state.expanded.insert(state.root.clone());
        state.load(&state.root.clone());
        state
    }

    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    pub(super) fn set_root(&mut self, root: PathBuf) {
        self.root = root;
        self.expanded.clear();
        self.dirs.clear();
        self.expanded.insert(self.root.clone());
        self.load(&self.root.clone());
    }

    /// 清空目录缓存并重新读取已展开的目录。
    pub(super) fn refresh(&mut self) {
        self.dirs.clear();
        let expanded: Vec<PathBuf> = self.expanded.iter().cloned().collect();
        for dir in expanded {
            if dir.is_dir() {
                self.load(&dir);
            } else {
                self.expanded.remove(&dir);
            }
        }
        self.load(&self.root.clone());
    }

    pub(super) fn toggle(&mut self, dir: &Path) {
        if !self.expanded.insert(dir.to_path_buf()) {
            self.expanded.remove(dir);
        } else {
            self.load(dir);
        }
    }

    /// 展开 `path` 的所有祖先（打开文件 / 快速打开后定位）。
    pub(super) fn reveal(&mut self, path: &Path) {
        let Ok(relative) = path.strip_prefix(&self.root) else {
            return;
        };
        let mut current = self.root.clone();
        self.expanded.insert(current.clone());
        self.load(&current);
        for component in relative.components() {
            current = current.join(component.as_os_str());
            if current == path {
                break; // 文件本身不展开
            }
            if current.is_dir() {
                self.expanded.insert(current.clone());
                self.load(&current.clone());
            }
        }
    }

    fn load(&mut self, dir: &Path) {
        if self.dirs.contains_key(dir) {
            return;
        }
        let mut entries = Vec::new();
        if let Ok(read) = std::fs::read_dir(dir) {
            for entry in read.filter_map(Result::ok) {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name == ".git" {
                    continue; // 版本库内部文件不进入文件树
                }
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                entries.push(Entry {
                    path: entry.path(),
                    hidden: name.starts_with('.'),
                    name,
                    is_dir: file_type.is_dir(),
                });
            }
        }
        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        self.dirs.insert(dir.to_path_buf(), entries);
    }

    /// 当前展开状态下的扁平可见行（目录在前、文件在后）。
    fn visible(&mut self) -> Vec<Row> {
        let mut rows = Vec::new();
        let root = self.root.clone();
        self.walk(&root, 0, &mut rows);
        rows
    }

    fn walk(&mut self, dir: &Path, depth: usize, rows: &mut Vec<Row>) {
        let Some(entries) = self.dirs.get(dir).cloned() else {
            return;
        };
        for entry in entries {
            let expanded = entry.is_dir && self.expanded.contains(&entry.path);
            rows.push(Row {
                path: entry.path.clone(),
                name: entry.name,
                is_dir: entry.is_dir,
                depth,
                hidden: entry.hidden,
            });
            if expanded {
                self.walk(&entry.path, depth + 1, rows);
            }
        }
    }
}

/// 侧栏渲染（Root::render 调用）。
pub(super) fn render(root: &mut Root, cx: &mut gpui::Context<Root>) -> gpui::Div {
    let theme = root.theme;
    let active = root
        .active_editor()
        .and_then(|editor| editor.read(cx).meta().path.clone());
    let root_name = root
        .sidebar
        .root()
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.sidebar.root().display().to_string());
    let rows = root.sidebar.visible();
    let scroll = root.sidebar.scroll.clone();
    let mut row_elements = Vec::with_capacity(rows.len());
    for (index, row) in rows.into_iter().enumerate() {
        row_elements.push(row_element(root, theme, active.as_deref(), index, row, cx));
    }

    let header = gpui::div()
        .flex()
        .items_center()
        .gap_1()
        .h(px(30.))
        .px_2()
        .border_b_1()
        .border_color(rgb(theme.overlay))
        .child(
            gpui::div()
                .flex_1()
                .text_size(px(11.))
                .text_color(rgb(theme.muted))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(root_name),
        )
        .child(
            gpui::div()
                .id("sidebar-open-folder")
                .px_1()
                .text_size(px(12.))
                .text_color(rgb(theme.muted))
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|_, _: &MouseDownEvent, _, cx| prompt_open_folder(cx)),
                )
                .child("…"),
        )
        .child(
            gpui::div()
                .id("sidebar-refresh")
                .px_1()
                .text_size(px(12.))
                .text_color(rgb(theme.muted))
                .cursor(CursorStyle::PointingHand)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|root, _: &MouseDownEvent, _, cx| {
                        root.sidebar.refresh();
                        cx.notify();
                    }),
                )
                .child("⟳"),
        );

    let list = gpui::div()
        .id("sidebar-list")
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .track_scroll(&scroll)
        .py_1()
        .children(row_elements);

    gpui::div()
        .w(px(SIDEBAR_WIDTH))
        .h_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .bg(rgb(theme.surface))
        .border_r_1()
        .border_color(rgb(theme.overlay))
        .child(header)
        .child(list)
}

fn row_element(
    root: &mut Root,
    theme: nn_ui::Theme,
    active: Option<&Path>,
    index: usize,
    row: Row,
    cx: &mut gpui::Context<Root>,
) -> gpui::Stateful<gpui::Div> {
    let is_active = !row.is_dir && active == Some(row.path.as_path());
    let expanded = row.is_dir && root.sidebar.expanded.contains(&row.path);
    let icon = if row.is_dir {
        if expanded { "▾" } else { "▸" }
    } else {
        "·"
    };
    let color = if is_active {
        theme.blue
    } else if row.hidden {
        theme.muted
    } else {
        theme.fg
    };
    let path = row.path.clone();
    let is_dir = row.is_dir;
    gpui::div()
        .id(("sidebar-row", index))
        .flex()
        .items_center()
        .gap_1()
        .h(px(ROW_HEIGHT))
        .pl(px(6. + row.depth as f32 * 12.))
        .pr_2()
        .bg(rgb(if is_active {
            theme.body_bg
        } else {
            theme.surface
        }))
        .text_size(px(11.))
        .text_color(rgb(color))
        .cursor(CursorStyle::PointingHand)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                if is_dir {
                    root.sidebar.toggle(&path);
                    cx.notify();
                } else {
                    if root.open_path(path.clone(), cx) {
                        root.focus_active(window, cx);
                        root.sync_window_title(window, cx);
                    }
                    cx.notify();
                }
            }),
        )
        .child(
            gpui::div()
                .w(px(12.))
                .text_color(rgb(theme.muted))
                .child(icon),
        )
        .child(
            gpui::div()
                .flex_1()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(row.name),
        )
}

/// 平台文件夹选择器；选中后切换工作区根并定位当前文件。
pub(super) fn prompt_open_folder(cx: &mut gpui::Context<Root>) {
    let receiver = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("打开文件夹".into()),
    });
    cx.spawn(async move |this, cx| {
        let selected = match receiver.await {
            Ok(Ok(Some(mut paths))) => paths.pop(),
            Ok(Ok(None)) | Err(_) => None,
            Ok(Err(err)) => {
                this.update(cx, |root, cx| {
                    if let Some(editor) = root.active_editor() {
                        editor.update(cx, |editor, cx| {
                            editor.set_status(format!("文件夹选择器不可用：{err}"), cx)
                        });
                    }
                })
                .ok();
                None
            }
        };
        if let Some(folder) = selected {
            this.update(cx, |root, cx| root.set_workspace_root(folder, cx))
                .ok();
        }
    })
    .detach();
}

impl Root {
    /// 侧栏展开状态（自测 / 菜单勾选）。
    pub(super) fn sidebar_is_open(&self) -> bool {
        self.sidebar_open
    }

    pub(super) fn set_workspace_root(&mut self, root: PathBuf, cx: &mut gpui::Context<Self>) {
        if !root.is_dir() {
            return;
        }
        self.sidebar.set_root(root);
        if let Some(active) = self
            .active_editor()
            .and_then(|editor| editor.read(cx).meta().path.clone())
        {
            self.sidebar.reveal(&active);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_project(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nextnote-sidebar-test-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/nested")).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        std::fs::write(dir.join("README.md"), "").unwrap();
        std::fs::write(dir.join("src/main.rs"), "").unwrap();
        std::fs::write(dir.join("src/nested/lib.rs"), "").unwrap();
        std::fs::write(dir.join("docs/guide.md"), "").unwrap();
        std::fs::write(dir.join(".hidden"), "").unwrap();
        std::fs::write(dir.join(".git/config"), "").unwrap();
        dir
    }

    #[test]
    fn lists_directories_first_and_skips_git() {
        let dir = temp_project("list");
        let mut sidebar = SidebarState::new(dir.clone());
        let rows = sidebar.visible();
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names[0], "docs", "目录排在文件前");
        assert_eq!(names[1], "src");
        assert!(names.contains(&"README.md"));
        assert!(names.contains(&".hidden"), "隐藏文件仍展示（弱化颜色）");
        assert!(!names.contains(&"config"), ".git 内容不进入文件树");
        assert!(rows.iter().find(|row| row.name == "src").unwrap().is_dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn expanding_adds_children_with_depth() {
        let dir = temp_project("expand");
        let mut sidebar = SidebarState::new(dir.clone());
        sidebar.toggle(&dir.join("src"));
        let rows = sidebar.visible();
        let main = rows.iter().find(|row| row.name == "main.rs").unwrap();
        assert_eq!(main.depth, 1);
        // 再展开嵌套目录
        sidebar.toggle(&dir.join("src/nested"));
        let rows = sidebar.visible();
        let lib = rows.iter().find(|row| row.name == "lib.rs").unwrap();
        assert_eq!(lib.depth, 2);
        // 收起后子项消失
        sidebar.toggle(&dir.join("src"));
        let rows = sidebar.visible();
        assert!(rows.iter().all(|row| row.name != "main.rs"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reveal_expands_ancestors_and_ignores_outside_paths() {
        let dir = temp_project("reveal");
        let mut sidebar = SidebarState::new(dir.clone());
        let target = dir.join("src/nested/lib.rs");
        sidebar.reveal(&target);
        let rows = sidebar.visible();
        let lib = rows.iter().find(|row| row.name == "lib.rs").unwrap();
        assert_eq!(lib.depth, 2);
        // 工作区外的路径不改变展开状态
        sidebar.reveal(Path::new("/tmp/outside.txt"));
        let rows = sidebar.visible();
        assert!(rows.iter().all(|row| row.name != "outside.txt"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
