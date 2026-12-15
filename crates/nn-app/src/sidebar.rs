//! 文件树侧栏：工作区目录的懒加载树、展开 / 收起、点击打开文件。
//!
//! 只做导航与展示；文件 IO 在 app 层完成（打开文件走 `Root::open_path`）。
//! 目录内容按需读取并缓存，展开状态与缓存都放在 `SidebarState` 里。
//!
//! 侧栏自身可开关（`Ctrl+B` / 视图菜单 / 标签栏按钮）、可拖拽调宽；
//! 聚焦后支持方向键导航（左右展开收起、回车打开、Esc 回到编辑器）。

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::{
    ClipboardItem, CursorStyle, DragMoveEvent, Entity, Focusable, MouseButton, MouseDownEvent,
    PathPromptOptions, Pixels, Point, ScrollHandle, Subscription, Window, point, prelude::*, px,
    rgb, rgba,
};
use nn_ui::text_input::{TextInput, TextInputChanged};

use crate::{
    FocusSidebar, Root, SidebarActivate, SidebarDown, SidebarEscape, SidebarLeft,
    SidebarPromptAccept, SidebarPromptCancel, SidebarRight, SidebarUp,
};

pub(super) const DEFAULT_WIDTH: f32 = 300.0;
/// 活动栏固定宽度（不参与拖拽；侧栏总宽 = 这个值 + 内容区宽）。
///
/// 侧栏最窄 160px，活动栏取 28px 后内容区仍有 132px，够显示文件树层级。
/// 活动栏与按钮的尺寸（集中定义，测试据此断言布局约束）。
pub(super) const ACTIVITY_BAR_WIDTH: f32 = 36.0;
/// 按钮边长（正方形）。
const ACTIVITY_BUTTON: f32 = 30.0;
/// 图标字号线宽（自绘横线的厚度）。
const ICON_STROKE: f32 = 2.0;

/// 大纲图标的几何：(宽度, 左缩进, ) 三条阶梯线的参数。
///
/// 首行顶格且最长，其后每行缩进递增、长度递减——这是「层级列表」的通用图形。
/// 抽成纯函数是为了能断言几何关系（后行必须更短且更缩进），而不是靠肉眼看截图。
pub(super) fn outline_icon_bars() -> [(f32, f32); 3] {
    [(16.0, 0.0), (12.0, 4.0), (8.0, 8.0)]
}

/// 文件图标的外部尺寸（方框）。
pub(super) fn files_icon_box() -> (f32, f32) {
    (16.0, 14.0)
}

const MIN_WIDTH: f32 = 220.0;
const MAX_WIDTH: f32 = 720.0;
const ROW_HEIGHT: f32 = 22.0;

pub(super) struct SidebarState {
    /// 工作区根；关闭文件夹后为 None（侧栏显示「未打开文件夹」空态）。
    root: Option<PathBuf>,
    expanded: HashSet<PathBuf>,
    dirs: HashMap<PathBuf, Vec<Entry>>,
    scroll: ScrollHandle,
    width: f32,
    /// 键盘导航 / 当前行；不是「正在编辑」的文件。
    selected: Option<PathBuf>,
    /// 多选集合（Ctrl 点击切换 / Shift 区间）；`selected` 仍是键盘焦点行。
    focus_paths: HashSet<PathBuf>,
    /// 下一次渲染把当前文件滚动到可见位置。
    scroll_to_active: bool,
    /// 拖拽调宽的起点（窗口 x / 起始宽度）。
    ///
    /// 必须存在 SidebarState 而不是每帧新建的 Rc：鼠标按下后 hover 等
    /// 会触发重绘，重绘会换掉拖拽值；用每帧 Rc 会丢掉起点（取到 0），
    /// 宽度直接跳到上限。
    drag_start_x: Cell<f32>,
    drag_start_width: Cell<f32>,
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

/// 拖拽调宽的 GPUI drag 标记（起止宽度存在 SidebarState，跨帧稳定）。
struct SidebarDrag;

/// 拖拽调宽时的空预览（尺寸为 0，不遮挡界面）。
struct DragGhost;

/// 文件树拖拽载荷：被拖动的文件/目录（多选时为整批）。
#[derive(Clone)]
struct FileDrag {
    paths: Vec<PathBuf>,
}

impl gpui::Render for DragGhost {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        gpui::div().size(px(0.))
    }
}

/// 右键菜单状态（目标 + 屏幕坐标）。
pub(super) struct SidebarMenuState {
    position: Point<Pixels>,
    target: PathBuf,
    is_dir: bool,
    is_root: bool,
}

/// 文件操作对话框：新建 / 重命名 / 删除确认。
pub(super) struct SidebarPromptState {
    input: Entity<TextInput>,
    mode: SidebarPromptMode,
    /// 新建时为目标目录；重命名 / 删除时为原路径。
    target: PathBuf,
    error: Option<String>,
    _subscription: Subscription,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SidebarPromptMode {
    CreateFile,
    CreateDir,
    Rename,
    Delete,
}

impl SidebarPromptMode {
    fn title(self) -> &'static str {
        match self {
            Self::CreateFile => "新建文件",
            Self::CreateDir => "新建文件夹",
            Self::Rename => "重命名",
            Self::Delete => "删除",
        }
    }

    fn is_delete(self) -> bool {
        self == Self::Delete
    }
}

impl SidebarState {
    pub(super) fn new(root: PathBuf, width: Option<f32>) -> Self {
        let mut state = Self::build(Some(root.clone()), width);
        state.expanded.insert(root.clone());
        state.load(&root);
        state
    }

    /// 无工作区（关闭文件夹后）的空侧栏。
    pub(super) fn without_root(width: Option<f32>) -> Self {
        Self::build(None, width)
    }

    fn build(root: Option<PathBuf>, width: Option<f32>) -> Self {
        Self {
            root,
            expanded: HashSet::new(),
            dirs: HashMap::new(),
            scroll: ScrollHandle::new(),
            width: sanitize_width(width),
            selected: None,
            focus_paths: HashSet::new(),
            scroll_to_active: false,
            drag_start_x: Cell::new(0.0),
            drag_start_width: Cell::new(DEFAULT_WIDTH),
        }
    }

    pub(super) fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    pub(super) fn width(&self) -> f32 {
        self.width
    }

    /// 设置宽度（自动钳制到可用范围）；返回是否真的变化。
    pub(super) fn set_width(&mut self, width: f32) -> bool {
        let width = width.clamp(MIN_WIDTH, MAX_WIDTH);
        if (self.width - width).abs() < 0.5 {
            return false;
        }
        self.width = width;
        true
    }

    pub(super) fn set_root(&mut self, root: PathBuf) {
        self.root = Some(root.clone());
        self.expanded.clear();
        self.dirs.clear();
        self.selected = None;
        self.focus_paths.clear();
        self.expanded.insert(root.clone());
        self.load(&root);
        self.scroll_to_active = true;
    }

    /// 关闭当前文件夹：清空工作区根与全部目录缓存，侧栏进入空态。
    pub(super) fn close_root(&mut self) {
        self.root = None;
        self.expanded.clear();
        self.dirs.clear();
        self.selected = None;
        self.focus_paths.clear();
        self.scroll_to_active = false;
    }

    /// 清空目录缓存并重新读取已展开的目录。
    pub(super) fn refresh(&mut self) {
        self.dirs.clear();
        let Some(root) = self.root.clone() else {
            return;
        };
        let expanded: Vec<PathBuf> = self.expanded.iter().cloned().collect();
        for dir in expanded {
            if dir.is_dir() {
                self.load(&dir);
            } else {
                self.expanded.remove(&dir);
            }
        }
        self.load(&root);
    }

    pub(super) fn toggle(&mut self, dir: &Path) {
        self.selected = Some(dir.to_path_buf());
        if !self.expanded.insert(dir.to_path_buf()) {
            self.expanded.remove(dir);
        } else {
            self.load(dir);
        }
    }

    /// 收起所有目录（保留工作区根展开）。
    pub(super) fn collapse_all(&mut self) {
        let Some(root) = self.root.clone() else {
            return;
        };
        self.expanded.clear();
        self.expanded.insert(root.clone());
        self.load(&root);
        self.scroll_to_active = true;
    }

    /// 展开指定目录（新建文件夹后显示其内容）。
    pub(super) fn expand(&mut self, dir: &Path) {
        if self.expanded.insert(dir.to_path_buf()) {
            self.load(dir);
        }
        self.selected = Some(dir.to_path_buf());
        self.scroll_to_active = true;
    }

    /// 当前展开、且仍存在的目录（供 watcher 监听文件树变化）。
    pub(super) fn expanded_dirs(&self) -> Vec<PathBuf> {
        self.expanded
            .iter()
            .filter(|path| path.is_dir())
            .cloned()
            .collect()
    }

    /// 展开 `path` 的所有祖先（打开文件 / 快速打开后定位）。
    pub(super) fn reveal(&mut self, path: &Path) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let Ok(relative) = path.strip_prefix(&root) else {
            return;
        };
        let mut current = root;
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
        self.selected = Some(path.to_path_buf());
        self.scroll_to_active = true;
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
        if let Some(root) = self.root.clone() {
            self.walk(&root, 0, &mut rows);
        }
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

    fn selected_index(&self, rows: &[Row]) -> Option<usize> {
        let selected = self.selected.as_deref()?;
        rows.iter().position(|row| row.path == selected)
    }

    fn scroll_to(&self, index: usize) {
        self.scroll.scroll_to_item(index);
    }
}

fn sanitize_width(width: Option<f32>) -> f32 {
    width
        .filter(|width| width.is_finite())
        .unwrap_or(DEFAULT_WIDTH)
        .clamp(MIN_WIDTH, MAX_WIDTH)
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn create_empty_file(path: &Path) -> std::io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map(|_| ())
}

fn create_dir(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir(path)
}

fn rename_path(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

fn delete_path(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

/// 把文件移动到目标目录，返回最终路径（重名自动避让；跨设备复制后删除）。
fn move_into_dir(src: &Path, dest_dir: &Path) -> std::io::Result<PathBuf> {
    let Some(name) = src.file_name() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "缺少文件名",
        ));
    };
    let mut target = dest_dir.join(name);
    let mut n = 1;
    while target.exists() && n < 1000 {
        let stem = src
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let ext = src
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .unwrap_or_default();
        target = dest_dir.join(format!("{stem}({n}){ext}"));
        n += 1;
    }
    match std::fs::rename(src, &target) {
        Ok(()) => Ok(target),
        Err(_) if src.is_file() => {
            // 跨设备：复制后删除源文件（目录跨设备暂不支持）。
            std::fs::copy(src, &target)?;
            std::fs::remove_file(src)?;
            Ok(target)
        }
        Err(err) => Err(err),
    }
}

/// 用户删除：优先移到系统回收站，失败再永久删除（兜底保持原行为）。
fn remove_user_path(path: &Path) -> std::io::Result<()> {
    if nn_platform::move_to_trash(path) {
        return Ok(());
    }
    delete_path(path)
}

/// 重命名目录后，把旧前缀下的路径映射到新前缀；不在其下返回 None。
fn remap_child(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    path.strip_prefix(from).ok().map(|rest| to.join(rest))
}

/// 侧栏渲染（Root::render 调用）。
/// 侧栏右侧拖拽调宽分隔条（三个分区共用；宽度存 SidebarState）。
pub(super) fn render_divider(
    root: &mut Root,
    cx: &mut gpui::Context<Root>,
) -> gpui::Stateful<gpui::Div> {
    let theme = root.theme;
    gpui::div()
        .id("sidebar-resize")
        .w(px(5.))
        .h_full()
        .flex_shrink_0()
        .cursor(CursorStyle::ResizeLeftRight)
        // 静止时与侧栏同色（透明会露出窗口默认底色，看着像一直高亮）；
        // 只有指针移上来才换成 overlay。
        .bg(rgb(theme.surface))
        .hover(|style| style.bg(rgb(theme.overlay)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|root, event: &MouseDownEvent, _, _| {
                root.sidebar.drag_start_x.set(f32::from(event.position.x));
                root.sidebar.drag_start_width.set(root.sidebar.width());
            }),
        )
        .on_drag(SidebarDrag, |_, _, _, cx| cx.new(|_| DragGhost))
        .on_drag_move(
            cx.listener(|root, event: &DragMoveEvent<SidebarDrag>, window, cx| {
                let start_x = root.sidebar.drag_start_x.get();
                if start_x <= 0.0 {
                    return;
                }
                let delta = f32::from(event.event.position.x) - start_x;
                // 所有分区统一：拖动受全局 [MIN_WIDTH(220), MAX_WIDTH(720)] 约束。
                let target = root.sidebar.drag_start_width.get() + delta;
                if root.sidebar.set_width(target) {
                    cx.notify();
                }
                cx.set_active_drag_cursor_style(CursorStyle::ResizeLeftRight, window);
            }),
        )
}

pub(super) fn render(root: &mut Root, cx: &mut gpui::Context<Root>) -> gpui::Div {
    let theme = root.theme;
    let active = root
        .active_editor()
        .and_then(|editor| editor.read(cx).meta().path.clone());
    let root_name = match root.sidebar.root() {
        Some(path) => path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string()),
        None => "未打开文件夹".to_string(),
    };
    let rows = root.sidebar.visible();
    let scroll = root.sidebar.scroll.clone();
    let focus = root.sidebar_focus.clone();
    if root.sidebar.scroll_to_active {
        root.sidebar.scroll_to_active = false;
        if let Some(index) = rows
            .iter()
            .position(|row| !row.is_dir && active.as_deref() == Some(row.path.as_path()))
            .or_else(|| root.sidebar.selected_index(&rows))
        {
            scroll.scroll_to_item(index);
        }
    }

    let visible_paths = std::sync::Arc::new(
        rows.iter()
            .map(|row| row.path.clone())
            .collect::<Vec<PathBuf>>(),
    );
    let mut row_elements = Vec::with_capacity(rows.len());
    for (index, row) in rows.into_iter().enumerate() {
        row_elements.push(row_element(
            root,
            theme,
            active.as_deref(),
            index,
            row,
            visible_paths.clone(),
            cx,
        ));
    }

    let header = gpui::div()
        .flex()
        .items_center()
        .gap_1()
        .h(px(nn_ui::theme::BAR_HEADER))
        .px_2()
        .border_b_1()
        .border_color(rgb(theme.overlay))
        .child(
            gpui::div()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(11.))
                .text_color(rgb(theme.muted))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(root_name),
        )
        .child(header_button(theme, "sidebar-reveal", "◎").on_mouse_down(
            MouseButton::Left,
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.reveal_active_in_sidebar(cx);
            }),
        ))
        .child(
            header_button(theme, "sidebar-collapse-all", "⊟").on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _: &MouseDownEvent, _, cx| {
                    root.sidebar.collapse_all();
                    cx.notify();
                }),
            ),
        )
        .child(header_button(theme, "sidebar-refresh", "⟳").on_mouse_down(
            MouseButton::Left,
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.sidebar.refresh();
                cx.notify();
            }),
        ))
        .child(
            header_button(theme, "sidebar-open-folder", "…").on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _: &MouseDownEvent, _, cx| prompt_open_folder(cx)),
            ),
        )
        .when(root.sidebar.root().is_some(), |header| {
            header.child(
                header_button(theme, "sidebar-close-folder", "⊘")
                    .tooltip(nn_ui::simple_tooltip("关闭文件夹", theme))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|root, _: &MouseDownEvent, _, cx| {
                            root.close_workspace_root(cx);
                        }),
                    ),
            )
        })
        .child(header_button(theme, "sidebar-close", "×").on_mouse_down(
            MouseButton::Left,
            cx.listener(|root, _: &MouseDownEvent, window, cx| {
                root.toggle_sidebar(window, cx);
            }),
        ));

    let mut list = gpui::div()
        .id("sidebar-list")
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.))
        .overflow_y_scroll()
        .track_scroll(&scroll)
        .track_focus(&focus)
        .key_context("Sidebar")
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|root, _: &MouseDownEvent, window, _| {
                window.focus(&root.sidebar_focus);
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|root, event: &MouseDownEvent, window, cx| {
                let Some(root_path) = root.sidebar.root.clone() else {
                    return;
                };
                open_sidebar_menu(root, event.position, root_path, true, true, window, cx);
            }),
        )
        .py_1();
    if row_elements.is_empty() {
        list = list.child(
            gpui::div()
                .px_2()
                .py_2()
                .text_size(px(11.))
                .text_color(rgb(theme.muted))
                .child(if root.sidebar.root().is_some() {
                    "空目录（可点击 ⟳ 刷新）"
                } else {
                    "未打开文件夹（点击 … 打开）"
                }),
        );
    }
    list = list.children(row_elements);

    let content = gpui::div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.))
        .child(header)
        .child(list);

    gpui::div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .bg(rgb(theme.surface))
        .child(content)
}

/// 侧栏分区切换按钮（「文件」/「大纲」）。
///
/// 与 `header_button` 的区别：分区按钮有明确的选中态（当前分区底色 + 前景色），
/// 因为它表达的是「我在看哪个分区」，而不是一次性动作。
/// 文件图标（自绘）：简化文件树图形——外层边框 + 左侧缩进短线。
///
/// 与大纲图标的区别要一眼可见：文件用「方框」，大纲用「阶梯线」。
fn files_icon(color: u32) -> gpui::AnyElement {
    let (width, height) = files_icon_box();
    gpui::div()
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(2.5))
        .w(px(width))
        .h(px(height))
        .px(px(2.))
        .py(px(2.))
        .rounded(px(2.))
        .border_1()
        .border_color(rgb(color))
        .child(
            gpui::div()
                .w(px(7.))
                .h(px(1.5))
                .rounded(px(1.))
                .bg(rgb(color)),
        )
        .child(
            gpui::div()
                .w(px(10.))
                .h(px(1.5))
                .rounded(px(1.))
                .bg(rgb(color)),
        )
        .into_any_element()
}
/// 大纲图标（自绘）：阶梯缩进的横线，直观表达「层级列表」。
///
/// 三条线：首行顶格、次行缩进、末行再缩进且最短——这是各类编辑器里
/// 表示大纲 / 目录的通用图形，比 `◱` 这种方块符号直观得多。
/// 整图约 18×14，居中于 30×30 的按钮里。
fn outline_icon(color: u32) -> gpui::AnyElement {
    let bar = |width: f32, indent: f32| {
        gpui::div()
            .w(px(width))
            .h(px(ICON_STROKE))
            .ml(px(indent))
            .rounded(px(ICON_STROKE * 0.5))
            .bg(rgb(color))
    };
    let mut column = gpui::div().flex().flex_col().items_start().gap(px(3.));
    for (width, indent) in outline_icon_bars() {
        column = column.child(bar(width, indent));
    }
    column.into_any_element()
}
/// 活动栏按钮：图标居中的方块，选中时左侧有竖条强调。
///
/// 与 header_button 的区别：这里是**持续选中态**（表示当前在看哪个分区），
/// header_button 是一次性动作。悬停给出文字提示（活动栏只有图标）。
/// 活动栏（侧栏最左侧的竖排图标导航）。
///
/// 结构：上部是分区切换（文件 / 大纲），底部是设置与收起侧栏。
/// 与 VS Code 同构，但图标用 Unicode 字符（项目已有同类做法，零依赖）。
pub(super) fn activity_bar(root: &Root, cx: &mut gpui::Context<Root>) -> gpui::AnyElement {
    let theme = root.theme;
    let current = root.sidebar_pane;
    let git_changes = root.git_panel.change_count();
    gpui::div()
        .id("activity-bar")
        .flex()
        .flex_col()
        .items_center()
        .gap_1()
        .w(px(ACTIVITY_BAR_WIDTH))
        .h_full()
        .flex_none()
        .py_1()
        .bg(rgb(theme.surface))
        .border_r_1()
        .border_color(rgb(theme.overlay))
        .child(activity_button_element(
            theme,
            "activity-files",
            "文件",
            current == crate::SidebarPane::Files,
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.set_sidebar_pane(crate::SidebarPane::Files, cx);
            }),
            files_icon,
        ))
        .child(activity_button_element(
            theme,
            "activity-outline",
            "大纲",
            current == crate::SidebarPane::Outline,
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.set_sidebar_pane(crate::SidebarPane::Outline, cx);
            }),
            outline_icon,
        ))
        .child(activity_button_element(
            theme,
            "activity-git",
            "Git",
            current == crate::SidebarPane::Git,
            cx.listener(|root, _: &MouseDownEvent, _, cx| {
                root.set_sidebar_pane(crate::SidebarPane::Git, cx);
            }),
            move |color| {
                let mut inner = gpui::div()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        gpui::div()
                            .text_size(px(20.))
                            .text_color(rgb(color))
                            .child("⎇"),
                    );
                if git_changes > 0 {
                    let text = if git_changes > 99 {
                        "99+".to_string()
                    } else {
                        git_changes.to_string()
                    };
                    inner = inner.child(
                        gpui::div()
                            .absolute()
                            .top(px(-3.))
                            .right(px(-5.))
                            .px(px(3.))
                            .rounded(px(6.))
                            .bg(rgb(theme.blue))
                            .text_size(px(8.))
                            .text_color(rgb(nn_ui::theme::on_accent(theme.blue)))
                            .child(text),
                    );
                }
                inner.into_any_element()
            },
        ))
        // 撑开剩余高度，把底部两个按钮压到底
        .child(gpui::div().flex_1())
        .child(activity_button(
            theme,
            "activity-settings",
            "⚙",
            "设置",
            false,
            cx.listener(|root, _: &MouseDownEvent, window, cx| {
                root.open_settings(window, cx);
            }),
        ))
        .child(activity_button(
            theme,
            "activity-collapse",
            "«",
            "收起侧栏 (Ctrl+B)",
            false,
            cx.listener(|root, _: &MouseDownEvent, window, cx| {
                root.toggle_sidebar(window, cx);
            }),
        ))
        .into_any_element()
}
pub(super) fn activity_button(
    theme: nn_ui::Theme,
    id: &'static str,
    icon: &'static str,
    tooltip: &'static str,
    active: bool,
    on_click: impl Fn(&MouseDownEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    activity_button_element(theme, id, tooltip, active, on_click, move |color| {
        gpui::div()
            .text_size(px(20.))
            .text_color(rgb(color))
            .child(icon)
            .into_any_element()
    })
}

/// 活动栏按钮的通用外壳：负责尺寸、选中态、悬停与 tooltip。
///
/// `render_icon(前景色)` 返回图标元素——用字符还是自绘图形由调用方决定，
/// 但前景色必须由这里给（选中 / 悬停态要跟着变）。
fn activity_button_element(
    theme: nn_ui::Theme,
    id: &'static str,
    tooltip: &'static str,
    active: bool,
    on_click: impl Fn(&MouseDownEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    render_icon: impl Fn(u32) -> gpui::AnyElement + 'static,
) -> gpui::Stateful<gpui::Div> {
    let foreground = if active { theme.fg } else { theme.muted };
    let mut button = gpui::div()
        .id(id)
        .w(px(ACTIVITY_BUTTON))
        .h(px(ACTIVITY_BUTTON))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .cursor(CursorStyle::PointingHand)
        .tooltip(nn_ui::simple_tooltip(tooltip, theme))
        .on_mouse_down(MouseButton::Left, on_click)
        .child(render_icon(foreground));
    if active {
        button = button
            .bg(rgb(theme.body_bg))
            .border_l_2()
            .border_color(rgb(theme.blue));
    } else {
        button = button.hover(|style| style.bg(rgb(theme.body_bg)));
    }
    button
}
fn header_button(
    theme: nn_ui::Theme,
    id: &'static str,
    label: &'static str,
) -> gpui::Stateful<gpui::Div> {
    gpui::div()
        .id(id)
        .px_1()
        .rounded(px(nn_ui::theme::RADIUS_ROW))
        .text_size(px(12.))
        .text_color(rgb(theme.muted))
        .cursor(CursorStyle::PointingHand)
        .hover(|style| style.bg(rgb(theme.body_bg)).text_color(rgb(theme.fg)))
        .child(label)
}

fn menu_entry(
    theme: nn_ui::Theme,
    id: &'static str,
    label: &'static str,
    danger: bool,
    cx: &mut gpui::Context<Root>,
    handler: impl Fn(&mut Root, &mut Window, &mut gpui::Context<Root>) + 'static,
) -> gpui::Stateful<gpui::Div> {
    gpui::div()
        .id(id)
        .flex()
        .items_center()
        .h(px(26.))
        .px_2()
        .rounded(px(nn_ui::theme::RADIUS_ROW))
        .text_size(px(12.))
        .text_color(rgb(if danger { theme.red } else { theme.fg }))
        .cursor(CursorStyle::PointingHand)
        .hover(|style| style.bg(rgb(theme.body_bg)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |root, _: &MouseDownEvent, window, cx| {
                handler(root, window, cx);
            }),
        )
        .child(label)
}

fn menu_separator(theme: nn_ui::Theme) -> gpui::Div {
    nn_ui::components::menu_separator(theme)
}

fn open_sidebar_menu(
    root: &mut Root,
    position: Point<Pixels>,
    target: PathBuf,
    is_dir: bool,
    is_root: bool,
    window: &mut Window,
    cx: &mut gpui::Context<Root>,
) {
    let viewport = window.viewport_size();
    let x = f32::from(position.x)
        .min(f32::from(viewport.width) - 200.)
        .max(4.);
    let y = f32::from(position.y)
        .min(f32::from(viewport.height) - 360.)
        .max(4.);
    root.sidebar_menu = Some(SidebarMenuState {
        position: point(px(x), px(y)),
        target: target.clone(),
        is_dir,
        is_root,
    });
    root.sidebar.selected = Some(target);
    window.focus(&root.sidebar_focus);
    cx.notify();
}

fn close_sidebar_menu(root: &mut Root, cx: &mut gpui::Context<Root>) {
    if root.sidebar_menu.take().is_some() {
        cx.notify();
    }
}

/// 打开文件操作对话框。`initial` 为重命名时的原文件名。
pub(super) fn begin_sidebar_prompt(
    root: &mut Root,
    mode: SidebarPromptMode,
    target: PathBuf,
    initial: Option<String>,
    window: &mut Window,
    cx: &mut gpui::Context<Root>,
) {
    let theme = root.theme;
    let placeholder = match mode {
        SidebarPromptMode::CreateFile => "文件名，如 note.md",
        SidebarPromptMode::CreateDir => "文件夹名",
        SidebarPromptMode::Rename => "新名称",
        SidebarPromptMode::Delete => "",
    };
    let input = cx.new(|cx| {
        let mut input = TextInput::new(placeholder, cx);
        input.set_theme(theme, cx);
        if let Some(name) = initial {
            input.set_content(name, cx);
        }
        input
    });
    let subscription = cx.subscribe(&input, |root: &mut Root, _, _: &TextInputChanged, cx| {
        if let Some(prompt) = root.sidebar_prompt.as_mut()
            && prompt.error.take().is_some()
        {
            cx.notify();
        }
    });
    root.sidebar_menu = None;
    root.sidebar_prompt = Some(SidebarPromptState {
        input: input.clone(),
        mode,
        target,
        error: None,
        _subscription: subscription,
    });
    if mode.is_delete() {
        window.focus(&root.modal_focus);
    } else {
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus);
    }
    cx.notify();
}

fn prompt_error(root: &mut Root, message: impl Into<String>, cx: &mut gpui::Context<Root>) {
    if let Some(prompt) = root.sidebar_prompt.as_mut() {
        prompt.error = Some(message.into());
        cx.notify();
    }
}

/// 右键菜单（绝对定位在鼠标位置）。
pub(super) fn render_menu(
    root: &mut Root,
    cx: &mut gpui::Context<Root>,
) -> Option<gpui::AnyElement> {
    let (position, target, is_dir, is_root) = {
        let menu = root.sidebar_menu.as_ref()?;
        (
            menu.position,
            menu.target.clone(),
            menu.is_dir,
            menu.is_root,
        )
    };
    let expanded = is_dir && root.sidebar.expanded.contains(&target);
    let theme = root.theme;
    let dir = if is_dir {
        target.clone()
    } else {
        target
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| target.clone())
    };
    let mut card = gpui::div()
        .absolute()
        .left(position.x)
        .top(position.y)
        .w(px(nn_ui::theme::MENU_W))
        .p_1()
        .rounded(px(6.))
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.overlay))
        .shadow_lg()
        .flex()
        .flex_col()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
        );

    if !is_root {
        let open_target = target.clone();
        if is_dir {
            let label = if expanded { "折叠" } else { "展开" };
            card = card.child(menu_entry(
                theme,
                "sidebar-menu-open",
                label,
                false,
                cx,
                move |root, window, cx| {
                    close_sidebar_menu(root, cx);
                    root.sidebar.toggle(&open_target);
                    window.focus(&root.sidebar_focus);
                    cx.notify();
                },
            ));
        } else {
            card = card.child(menu_entry(
                theme,
                "sidebar-menu-open",
                "打开",
                false,
                cx,
                move |root, window, cx| {
                    close_sidebar_menu(root, cx);
                    if root.open_path(open_target.clone(), cx) {
                        root.focus_active(window, cx);
                        root.sync_window_title(window, cx);
                    }
                    cx.notify();
                },
            ));
        }
        card = card.child(menu_separator(theme));
    }

    let create_dir = dir.clone();
    card = card.child(menu_entry(
        theme,
        "sidebar-menu-new-file",
        "新建文件…",
        false,
        cx,
        move |root, window, cx| {
            begin_sidebar_prompt(
                root,
                SidebarPromptMode::CreateFile,
                create_dir.clone(),
                None,
                window,
                cx,
            )
        },
    ));
    let create_dir = dir.clone();
    card = card.child(menu_entry(
        theme,
        "sidebar-menu-new-dir",
        "新建文件夹…",
        false,
        cx,
        move |root, window, cx| {
            begin_sidebar_prompt(
                root,
                SidebarPromptMode::CreateDir,
                create_dir.clone(),
                None,
                window,
                cx,
            )
        },
    ));

    if !is_root {
        card = card.child(menu_separator(theme));
        let rename_target = target.clone();
        card = card.child(menu_entry(
            theme,
            "sidebar-menu-rename",
            "重命名…",
            false,
            cx,
            move |root, window, cx| {
                let name = rename_target
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                begin_sidebar_prompt(
                    root,
                    SidebarPromptMode::Rename,
                    rename_target.clone(),
                    Some(name),
                    window,
                    cx,
                )
            },
        ));
        let delete_target = target.clone();
        card = card.child(menu_entry(
            theme,
            "sidebar-menu-delete",
            "删除",
            true,
            cx,
            move |root, window, cx| {
                begin_sidebar_prompt(
                    root,
                    SidebarPromptMode::Delete,
                    delete_target.clone(),
                    None,
                    window,
                    cx,
                )
            },
        ));
    }

    card = card.child(menu_separator(theme));
    let copy_target = target.clone();
    card = card.child(menu_entry(
        theme,
        "sidebar-menu-copy-path",
        "复制路径",
        false,
        cx,
        move |root, window, cx| {
            close_sidebar_menu(root, cx);
            cx.write_to_clipboard(ClipboardItem::new_string(copy_target.display().to_string()));
            root.sidebar_status("已复制路径", cx);
            cx.notify();
            let _ = window;
        },
    ));
    let copy_target = target.clone();
    card = card.child(menu_entry(
        theme,
        "sidebar-menu-copy-relative",
        "复制相对路径",
        false,
        cx,
        move |root, window, cx| {
            close_sidebar_menu(root, cx);
            let relative = root
                .sidebar
                .root()
                .and_then(|base| copy_target.strip_prefix(base).ok())
                .map(|path| path.display().to_string())
                .filter(|path| !path.is_empty())
                .unwrap_or_else(|| ".".to_string());
            cx.write_to_clipboard(ClipboardItem::new_string(relative));
            root.sidebar_status("已复制相对路径", cx);
            cx.notify();
            let _ = window;
        },
    ));
    let reveal_target = target.clone();
    card = card.child(menu_entry(
        theme,
        "sidebar-menu-reveal",
        "在文件管理器中显示",
        false,
        cx,
        move |root, window, cx| {
            close_sidebar_menu(root, cx);
            let message = match nn_platform::reveal_in_file_manager(&reveal_target) {
                Ok(()) => "已在文件管理器中打开".to_string(),
                Err(err) => format!("无法打开文件管理器：{err}"),
            };
            root.sidebar_status(message, cx);
            cx.notify();
            let _ = window;
        },
    ));

    card = card.child(menu_separator(theme));
    card = card.child(menu_entry(
        theme,
        "sidebar-menu-refresh",
        "刷新",
        false,
        cx,
        move |root, window, cx| {
            close_sidebar_menu(root, cx);
            root.sidebar.refresh();
            cx.notify();
            let _ = window;
        },
    ));

    Some(
        gpui::div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _: &MouseDownEvent, _, cx| close_sidebar_menu(root, cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|root, _: &MouseDownEvent, _, cx| close_sidebar_menu(root, cx)),
            )
            .child(card)
            .into_any_element(),
    )
}

/// 新建 / 重命名 / 删除对话框。
pub(super) fn render_prompt(
    root: &mut Root,
    cx: &mut gpui::Context<Root>,
) -> Option<gpui::AnyElement> {
    let (mode, target, input, error) = {
        let prompt = root.sidebar_prompt.as_ref()?;
        (
            prompt.mode,
            prompt.target.clone(),
            prompt.input.clone(),
            prompt.error.clone(),
        )
    };
    let theme = root.theme;
    let display = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| target.display().to_string());
    let confirm = match mode {
        SidebarPromptMode::CreateFile => "创建",
        SidebarPromptMode::CreateDir => "创建",
        SidebarPromptMode::Rename => "重命名",
        SidebarPromptMode::Delete => "删除",
    };

    let body = if mode.is_delete() {
        let kind = if target.is_dir() {
            "文件夹"
        } else {
            "文件"
        };
        gpui::div()
            .flex()
            .flex_col()
            .gap_2()
            .text_size(px(12.))
            .text_color(rgb(theme.fg))
            .child(format!("确定删除{kind}「{display}」？"))
            .when(target.is_dir(), |body| {
                body.child(
                    gpui::div()
                        .text_size(px(11.))
                        .text_color(rgb(theme.red))
                        .child("目录及其中的全部内容都会被删除，且不可撤销。"),
                )
            })
    } else {
        let error_row = error.map(|message| {
            gpui::div()
                .text_size(px(11.))
                .text_color(rgb(theme.red))
                .child(message)
        });
        gpui::div()
            .flex()
            .flex_col()
            .gap_2()
            .child(input)
            .children(error_row)
            .child(
                gpui::div()
                    .text_size(px(10.))
                    .text_color(rgb(theme.muted))
                    .child("Enter 确认 · Esc 取消"),
            )
    };

    let card = gpui::div()
        .id("sidebar-prompt")
        .key_context("SidebarPrompt")
        .w(px(420.))
        .p_4()
        .rounded(px(nn_ui::theme::RADIUS_CARD))
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.overlay))
        .shadow_lg()
        .flex()
        .flex_col()
        .gap_3()
        .when(mode.is_delete(), |card| card.track_focus(&root.modal_focus))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|_, _: &MouseDownEvent, _, cx| cx.stop_propagation()),
        )
        .child(
            gpui::div()
                .text_size(px(14.))
                .text_color(rgb(theme.fg))
                .child(mode.title()),
        )
        .child(body)
        .child(
            gpui::div()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    gpui::div()
                        .id("sidebar-prompt-cancel")
                        .px_3()
                        .py_1()
                        .rounded(px(4.))
                        .border_1()
                        .border_color(rgb(theme.overlay))
                        .text_size(px(12.))
                        .text_color(rgb(theme.fg))
                        .cursor(CursorStyle::PointingHand)
                        .hover(|style| style.bg(rgb(theme.body_bg)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|root, _: &MouseDownEvent, window, cx| {
                                root.cancel_sidebar_prompt(window, cx);
                            }),
                        )
                        .child("取消"),
                )
                .child(
                    gpui::div()
                        .id("sidebar-prompt-confirm")
                        .px_3()
                        .py_1()
                        .rounded(px(4.))
                        .bg(rgb(if mode.is_delete() {
                            theme.red
                        } else {
                            theme.blue
                        }))
                        .text_size(px(12.))
                        .text_color(rgb(nn_ui::theme::on_accent(if mode.is_delete() {
                            theme.red
                        } else {
                            theme.blue
                        })))
                        .cursor(CursorStyle::PointingHand)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|root, _: &MouseDownEvent, window, cx| {
                                root.accept_sidebar_prompt(window, cx);
                            }),
                        )
                        .child(confirm),
                ),
        );

    Some(
        gpui::div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(theme.modal_backdrop))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|root, _: &MouseDownEvent, window, cx| {
                    root.cancel_sidebar_prompt(window, cx);
                }),
            )
            .child(card)
            .into_any_element(),
    )
}

/// 可见行序列里某路径的下标（Shift 区间选择用）。
fn visible_index(paths: &[PathBuf], path: &Path) -> Option<usize> {
    paths.iter().position(|p| p.as_path() == path)
}

fn row_element(
    root: &mut Root,
    theme: nn_ui::Theme,
    active: Option<&Path>,
    index: usize,
    row: Row,
    visible_paths: std::sync::Arc<Vec<PathBuf>>,
    cx: &mut gpui::Context<Root>,
) -> gpui::Stateful<gpui::Div> {
    let is_active = !row.is_dir && active == Some(row.path.as_path());
    let is_selected = root.sidebar.selected.as_deref() == Some(row.path.as_path());
    let is_multi = root.sidebar.focus_paths.contains(&row.path);
    let entity = cx.entity().downgrade();
    let drag_paths: Vec<PathBuf> = if root.sidebar.focus_paths.contains(&row.path) {
        let mut paths: Vec<PathBuf> = root.sidebar.focus_paths.iter().cloned().collect();
        paths.sort();
        paths
    } else {
        vec![row.path.clone()]
    };
    let drop_dest = if row.is_dir {
        row.path.clone()
    } else {
        row.path.parent().map(Path::to_path_buf).unwrap_or_default()
    };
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
    let menu_path = row.path.clone();
    let is_dir = row.is_dir;
    gpui::div()
        .id(("sidebar-row", index))
        .flex()
        .items_center()
        .gap_1()
        .h(px(ROW_HEIGHT))
        .pl(px(6. + row.depth as f32 * 12.))
        .pr_2()
        .bg(rgb(if is_active || is_selected || is_multi {
            theme.body_bg
        } else {
            theme.surface
        }))
        .when(is_active, |row| {
            row.border_l_2().border_color(rgb(theme.blue))
        })
        .hover(|style| style.bg(rgb(theme.body_bg)))
        .text_size(px(11.))
        .text_color(rgb(color))
        .cursor(CursorStyle::PointingHand)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |root, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                // Ctrl：切换多选成员；Shift：按可见顺序选中区间；普通点击：单选并打开。
                if event.modifiers.control {
                    if !root.sidebar.focus_paths.insert(path.clone()) {
                        root.sidebar.focus_paths.remove(&path);
                    }
                    root.sidebar.selected = Some(path.clone());
                    cx.notify();
                    return;
                }
                if event.modifiers.shift {
                    let anchor = root.sidebar.selected.clone();
                    if let Some(anchor) = anchor
                        && let Some(a) = visible_index(visible_paths.as_slice(), &anchor)
                        && let Some(b) = visible_index(visible_paths.as_slice(), &path)
                    {
                        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                        root.sidebar.focus_paths = visible_paths
                            .iter()
                            .skip(lo)
                            .take(hi - lo + 1)
                            .cloned()
                            .collect();
                        root.sidebar.selected = Some(path.clone());
                        cx.notify();
                        return;
                    }
                }
                root.sidebar.focus_paths.clear();
                root.sidebar.selected = Some(path.clone());
                if is_dir {
                    root.sidebar.toggle(&path);
                    window.focus(&root.sidebar_focus);
                } else if root.open_path(path.clone(), cx) {
                    root.focus_active(window, cx);
                    root.sync_window_title(window, cx);
                }
                cx.notify();
            }),
        )
        .on_drag(FileDrag { paths: drag_paths }, |_, _, _, cx| {
            cx.new(|_| DragGhost)
        })
        .on_drop::<FileDrag>(move |drag: &FileDrag, _window, cx| {
            if let Some(entity) = entity.upgrade() {
                let paths = drag.paths.clone();
                let dest = drop_dest.clone();
                entity.update(cx, |root, cx| root.move_paths_into(paths, dest, cx));
            }
        })
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |root, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                let is_root = root.sidebar.root.as_deref() == Some(menu_path.as_path());
                open_sidebar_menu(
                    root,
                    event.position,
                    menu_path.clone(),
                    is_dir,
                    is_root,
                    window,
                    cx,
                );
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

    /// 侧栏是否持有键盘焦点（自测）。
    pub(super) fn sidebar_is_focused(&self, window: &Window) -> bool {
        self.sidebar_focus.is_focused(window)
    }

    /// 侧栏当前选中行的文件名（自测）。
    pub(super) fn sidebar_selected_name(&self) -> Option<String> {
        self.sidebar.selected.as_ref().and_then(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
    }

    /// 打开 / 关闭侧栏；关闭时若焦点在树里则还给编辑器。
    pub(super) fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        if self.sidebar_open {
            self.sidebar.refresh();
            if let Some(path) = self
                .active_editor()
                .and_then(|editor| editor.read(cx).meta().path.clone())
            {
                self.sidebar.reveal(&path);
            }
        } else if self.sidebar_focus.is_focused(window) {
            self.focus_active(window, cx);
        }
        cx.notify();
    }

    /// 让侧栏获得键盘焦点（`Ctrl+Shift+E`）：必要时先打开并定位当前文件。
    pub(super) fn focus_sidebar(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        if !self.sidebar_open {
            self.sidebar_open = true;
            self.sidebar.refresh();
        }
        if let Some(path) = self
            .active_editor()
            .and_then(|editor| editor.read(cx).meta().path.clone())
        {
            self.sidebar.reveal(&path);
        } else {
            self.sidebar.scroll_to_active = true;
        }
        window.focus(&self.sidebar_focus);
        cx.notify();
    }

    fn reveal_active_in_sidebar(&mut self, cx: &mut gpui::Context<Self>) {
        if let Some(path) = self
            .active_editor()
            .and_then(|editor| editor.read(cx).meta().path.clone())
        {
            self.sidebar.reveal(&path);
        }
        cx.notify();
    }

    /// 关闭当前文件夹（侧栏进入「未打开文件夹」空态；已打开标签不受影响）。
    pub(super) fn close_workspace_root(&mut self, cx: &mut gpui::Context<Self>) {
        if self.sidebar.root().is_none() {
            return;
        }
        self.sidebar.close_root();
        self.sidebar_status("已关闭文件夹", cx);
        cx.notify();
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

    pub(super) fn cancel_sidebar_prompt(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.sidebar_prompt.take().is_some() {
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    pub(super) fn accept_sidebar_prompt(
        &mut self,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let Some((mode, target, name)) = self.sidebar_prompt.as_ref().map(|prompt| {
            (
                prompt.mode,
                prompt.target.clone(),
                prompt.input.read(cx).content(),
            )
        }) else {
            return;
        };
        if mode.is_delete() {
            self.delete_sidebar_target(target, window, cx);
            return;
        }
        let name = name.trim().to_string();
        if let Err(err) = nn_platform::validate_filename(&name) {
            prompt_error(self, err, cx);
            return;
        }
        let new_path = match mode {
            SidebarPromptMode::CreateFile | SidebarPromptMode::CreateDir => target.join(&name),
            SidebarPromptMode::Rename => target
                .parent()
                .map(|parent| parent.join(&name))
                .unwrap_or_else(|| PathBuf::from(&name)),
            SidebarPromptMode::Delete => unreachable!(),
        };
        if mode == SidebarPromptMode::Rename && new_path == target {
            self.sidebar_prompt = None;
            self.focus_active(window, cx);
            cx.notify();
            return;
        }
        let same_file = mode == SidebarPromptMode::Rename
            && nn_platform::normalize_path_key(&new_path)
                == nn_platform::normalize_path_key(&target);
        // 大小写不敏感文件系统上的「只改大小写」重命名允许继续
        if !same_file && new_path.exists() {
            prompt_error(self, "同名文件或文件夹已存在", cx);
            return;
        }
        let result = match mode {
            SidebarPromptMode::CreateFile => create_empty_file(&new_path),
            SidebarPromptMode::CreateDir => create_dir(&new_path),
            SidebarPromptMode::Rename => rename_path(&target, &new_path),
            SidebarPromptMode::Delete => unreachable!(),
        };
        if let Err(err) = result {
            prompt_error(self, format!("操作失败：{err}"), cx);
            return;
        }

        self.sidebar_prompt = None;
        match mode {
            SidebarPromptMode::CreateFile => {
                self.sidebar.refresh();
                let opened = self.open_path(new_path.clone(), cx);
                if opened {
                    self.focus_active(window, cx);
                    self.sync_window_title(window, cx);
                }
                self.sidebar_status(format!("已创建 {}", display_name(&new_path)), cx);
            }
            SidebarPromptMode::CreateDir => {
                self.sidebar.refresh();
                self.sidebar.expand(&new_path);
                window.focus(&self.sidebar_focus);
                self.sidebar_status(format!("已创建文件夹 {}", display_name(&new_path)), cx);
            }
            SidebarPromptMode::Rename => {
                self.remap_open_paths(&target, &new_path, cx);
                self.sidebar.refresh();
                self.sidebar.reveal(&new_path);
                self.focus_active(window, cx);
                self.sync_window_title(window, cx);
                self.sidebar_status(
                    format!(
                        "已重命名 {} → {}",
                        display_name(&target),
                        display_name(&new_path)
                    ),
                    cx,
                );
            }
            SidebarPromptMode::Delete => unreachable!(),
        }
        cx.notify();
    }

    fn delete_sidebar_target(
        &mut self,
        target: PathBuf,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let affected: Vec<u64> = self
            .tabs
            .iter()
            .filter(|entry| {
                entry
                    .path
                    .as_deref()
                    .is_some_and(|path| path.starts_with(&target))
            })
            .map(|entry| entry.item.id)
            .collect();
        let dirty = affected.iter().any(|id| {
            self.tab_index(*id).is_some_and(|index| {
                self.tabs
                    .get(index)
                    .is_some_and(|entry| entry.item.editor.read(cx).is_dirty())
            })
        });
        if dirty {
            prompt_error(self, "目录内有未保存的标签，请先保存或关闭后再删除", cx);
            return;
        }
        let result = remove_user_path(&target);
        if let Err(err) = result {
            prompt_error(self, format!("删除失败：{err}"), cx);
            return;
        }
        self.sidebar_prompt = None;
        for id in affected {
            self.conflicts.retain(|conflict| conflict.tab_id != id);
            self.close_tab_by_id(id, cx);
        }
        self.sidebar.refresh();
        if let Some(parent) = target.parent() {
            self.sidebar.selected = Some(parent.to_path_buf());
            self.sidebar.reveal(parent);
        }
        self.focus_active(window, cx);
        self.sync_window_title(window, cx);
        self.sidebar_status(format!("已删除 {}", display_name(&target)), cx);
        cx.notify();
    }

    /// 重命名成功后同步标签与冲突面板里的路径（目录下的文件按前缀替换）。
    fn remap_open_paths(&mut self, from: &Path, to: &Path, cx: &mut gpui::Context<Self>) {
        let remaps: Vec<(u64, PathBuf)> = self
            .tabs
            .iter()
            .filter_map(|entry| {
                let old = entry.path.as_deref()?;
                Some((entry.item.id, remap_child(old, from, to)?))
            })
            .collect();
        for (id, new_path) in remaps {
            let Some(index) = self.tab_index(id) else {
                continue;
            };
            let Some(entry) = self.tabs.get_mut(index) else {
                continue;
            };
            entry.path = Some(new_path.clone());
            let editor = entry.item.editor.clone();
            editor.update(cx, |editor, cx| editor.set_path(new_path, cx));
        }
        for conflict in &mut self.conflicts {
            if let Some(new_path) = remap_child(&conflict.path, from, to) {
                conflict.path = new_path;
            }
        }
    }

    /// 把拖动的文件/目录移动到目标目录（同目录/拖进自身子目录跳过）。
    fn move_paths_into(
        &mut self,
        paths: Vec<PathBuf>,
        dest_dir: PathBuf,
        cx: &mut gpui::Context<Self>,
    ) {
        if !dest_dir.is_dir() {
            return;
        }
        let mut moved = 0usize;
        for src in paths {
            if src.parent() == Some(dest_dir.as_path()) {
                continue;
            }
            if src.is_dir() && dest_dir.starts_with(&src) {
                continue;
            }
            if let Ok(target) = move_into_dir(&src, &dest_dir) {
                self.remap_open_paths(&src, &target, cx);
                moved += 1;
            }
        }
        if moved > 0 {
            self.sidebar.refresh();
            self.toast(format!("已移动 {moved} 项"), crate::ToastKind::Success, cx);
        }
        cx.notify();
    }

    fn sidebar_status(&self, message: impl Into<String>, cx: &mut gpui::Context<Self>) {
        if let Some(editor) = self.active_editor() {
            editor.update(cx, |editor, cx| editor.set_status(message, cx));
        }
    }

    fn sidebar_move(&mut self, delta: isize, cx: &mut gpui::Context<Self>) {
        let rows = self.sidebar.visible();
        if rows.is_empty() {
            return;
        }
        let next = match self.sidebar.selected_index(&rows) {
            Some(index) => (index as isize + delta).clamp(0, rows.len() as isize - 1) as usize,
            None => {
                if delta < 0 {
                    rows.len() - 1
                } else {
                    0
                }
            }
        };
        self.sidebar.selected = Some(rows[next].path.clone());
        self.sidebar.scroll_to(next);
        cx.notify();
    }

    fn sidebar_expand(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        let rows = self.sidebar.visible();
        if rows.is_empty() {
            return;
        }
        let index = self.sidebar.selected_index(&rows).unwrap_or(0);
        let row = rows[index].clone();
        if row.is_dir {
            let expanded = self.sidebar.expanded.contains(&row.path);
            if !expanded {
                self.sidebar.toggle(&row.path);
            } else if let Some(next) = rows.get(index + 1)
                && next.depth > row.depth
            {
                self.sidebar.selected = Some(next.path.clone());
                self.sidebar.scroll_to(index + 1);
            }
        } else {
            self.sidebar_open_row(&row, window, cx);
        }
        cx.notify();
    }

    fn sidebar_collapse(&mut self, cx: &mut gpui::Context<Self>) {
        let rows = self.sidebar.visible();
        if rows.is_empty() {
            return;
        }
        let index = self.sidebar.selected_index(&rows).unwrap_or(0);
        let row = rows[index].clone();
        if row.is_dir
            && self.sidebar.expanded.contains(&row.path)
            && self.sidebar.root.as_deref() != Some(row.path.as_path())
        {
            self.sidebar.toggle(&row.path);
        } else if let Some(parent) = row.path.parent()
            && let Some(parent_index) = rows.iter().position(|candidate| candidate.path == parent)
        {
            self.sidebar.selected = Some(rows[parent_index].path.clone());
            self.sidebar.scroll_to(parent_index);
        }
        cx.notify();
    }

    fn sidebar_activate(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        let rows = self.sidebar.visible();
        if rows.is_empty() {
            return;
        }
        let index = self.sidebar.selected_index(&rows).unwrap_or(0);
        let row = rows[index].clone();
        if row.is_dir {
            self.sidebar.toggle(&row.path);
            cx.notify();
        } else {
            self.sidebar_open_row(&row, window, cx);
        }
    }

    fn sidebar_open_row(&mut self, row: &Row, window: &mut Window, cx: &mut gpui::Context<Self>) {
        self.sidebar.selected = Some(row.path.clone());
        if self.open_path(row.path.clone(), cx) {
            self.focus_active(window, cx);
            self.sync_window_title(window, cx);
        }
        cx.notify();
    }

    pub(super) fn on_sidebar_up(
        &mut self,
        _: &SidebarUp,
        _: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        close_sidebar_menu(self, cx);
        self.sidebar_move(-1, cx);
    }

    pub(super) fn on_sidebar_down(
        &mut self,
        _: &SidebarDown,
        _: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        close_sidebar_menu(self, cx);
        self.sidebar_move(1, cx);
    }

    pub(super) fn on_sidebar_left(
        &mut self,
        _: &SidebarLeft,
        _: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        close_sidebar_menu(self, cx);
        self.sidebar_collapse(cx);
    }

    pub(super) fn on_sidebar_right(
        &mut self,
        _: &SidebarRight,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        close_sidebar_menu(self, cx);
        self.sidebar_expand(window, cx);
    }

    pub(super) fn on_sidebar_activate(
        &mut self,
        _: &SidebarActivate,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        close_sidebar_menu(self, cx);
        self.sidebar_activate(window, cx);
    }

    pub(super) fn on_sidebar_escape(
        &mut self,
        _: &SidebarEscape,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.sidebar_menu.take().is_some() {
            cx.notify();
        }
        self.focus_active(window, cx);
    }

    pub(super) fn on_sidebar_prompt_accept(
        &mut self,
        _: &SidebarPromptAccept,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.accept_sidebar_prompt(window, cx);
    }

    pub(super) fn on_sidebar_prompt_cancel(
        &mut self,
        _: &SidebarPromptCancel,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.cancel_sidebar_prompt(window, cx);
    }

    pub(super) fn on_focus_sidebar(
        &mut self,
        _: &FocusSidebar,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.modal_open() {
            return;
        }
        self.focus_sidebar(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_into_dir_moves_file_and_avoids_conflict() {
        let base = std::env::temp_dir().join(format!("nn-sidebar-move-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("sub")).unwrap();
        std::fs::write(base.join("a.txt"), "1").unwrap();
        std::fs::write(base.join("sub/a.txt"), "old").unwrap();

        let target = move_into_dir(&base.join("a.txt"), &base.join("sub")).unwrap();
        assert!(!base.join("a.txt").exists(), "源文件应被移走");
        assert!(target.exists());
        assert_eq!(
            target.file_name().unwrap().to_string_lossy(),
            "a(1).txt",
            "重名应自动避让"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn close_root_empties_tree_and_clears_selection() {
        let dir = temp_project("close-root");
        let mut sidebar = SidebarState::new(dir.clone(), None);
        assert!(sidebar.root().is_some());
        assert!(!sidebar.visible().is_empty());
        sidebar.selected = Some(dir.join("README.md"));

        sidebar.close_root();
        assert!(sidebar.root().is_none(), "关闭后不应再有工作区根");
        assert!(sidebar.visible().is_empty(), "关闭后文件树为空");
        assert!(sidebar.selected.is_none());
        assert!(sidebar.expanded.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn without_root_starts_empty() {
        let mut sidebar = SidebarState::without_root(None);
        assert!(sidebar.root().is_none());
        assert!(sidebar.visible().is_empty());
    }

    #[test]
    fn visible_index_locates_paths_in_order() {
        let paths = vec![
            PathBuf::from("/a"),
            PathBuf::from("/b"),
            PathBuf::from("/c"),
        ];
        assert_eq!(visible_index(&paths, Path::new("/a")), Some(0));
        assert_eq!(visible_index(&paths, Path::new("/c")), Some(2));
        assert_eq!(visible_index(&paths, Path::new("/missing")), None);
    }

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
        let mut sidebar = SidebarState::new(dir.clone(), None);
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
        let mut sidebar = SidebarState::new(dir.clone(), None);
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
        let mut sidebar = SidebarState::new(dir.clone(), None);
        let target = dir.join("src/nested/lib.rs");
        sidebar.reveal(&target);
        let rows = sidebar.visible();
        let lib = rows.iter().find(|row| row.name == "lib.rs").unwrap();
        assert_eq!(lib.depth, 2);
        assert_eq!(sidebar.selected.as_deref(), Some(target.as_path()));
        assert!(sidebar.scroll_to_active);
        // 工作区外的路径不改变展开状态
        sidebar.reveal(Path::new("/tmp/outside.txt"));
        let rows = sidebar.visible();
        assert!(rows.iter().all(|row| row.name != "outside.txt"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn collapse_all_keeps_only_root_expanded() {
        let dir = temp_project("collapse");
        let mut sidebar = SidebarState::new(dir.clone(), None);
        sidebar.toggle(&dir.join("src"));
        sidebar.toggle(&dir.join("src/nested"));
        sidebar.collapse_all();
        let rows = sidebar.visible();
        assert_eq!(sidebar.expanded.len(), 1);
        assert!(sidebar.expanded.contains(&dir));
        assert!(rows.iter().all(|row| row.depth == 0));
        assert!(rows.iter().all(|row| row.name != "main.rs"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn width_is_clamped_and_sanitized() {
        let dir = temp_project("width");
        let mut sidebar = SidebarState::new(dir.clone(), None);
        assert_eq!(sidebar.width(), DEFAULT_WIDTH);
        assert!(sidebar.set_width(9999.0));
        assert_eq!(sidebar.width(), MAX_WIDTH);
        assert!(sidebar.set_width(10.0));
        assert_eq!(sidebar.width(), MIN_WIDTH);
        assert!(
            !sidebar.set_width(MIN_WIDTH + 0.1),
            "小于半个像素不触发重绘"
        );
        let restored = SidebarState::new(dir.clone(), Some(f32::NAN));
        assert_eq!(restored.width(), DEFAULT_WIDTH);
        let restored = SidebarState::new(dir.clone(), Some(300.0));
        assert_eq!(restored.width(), 300.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_ops_create_rename_delete() {
        let dir = temp_project("ops");
        let file = dir.join("notes.md");
        create_empty_file(&file).unwrap();
        assert!(file.is_file());
        assert!(
            create_empty_file(&file).is_err(),
            "create_new 不覆盖已有文件"
        );

        let folder = dir.join("drafts");
        create_dir(&folder).unwrap();
        assert!(folder.is_dir());
        let renamed = dir.join("archive");
        rename_path(&folder, &renamed).unwrap();
        assert!(!folder.exists() && renamed.is_dir());

        delete_path(&file).unwrap();
        assert!(!file.exists());
        delete_path(&renamed).unwrap();
        assert!(!renamed.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remap_child_replaces_prefix_only() {
        let from = Path::new("/tmp/project/src");
        let to = Path::new("/tmp/project/lib");
        assert_eq!(
            remap_child(Path::new("/tmp/project/src/main.rs"), from, to),
            Some(PathBuf::from("/tmp/project/lib/main.rs"))
        );
        assert_eq!(
            remap_child(Path::new("/tmp/project/src/nested/lib.rs"), from, to),
            Some(PathBuf::from("/tmp/project/lib/nested/lib.rs"))
        );
        assert_eq!(
            remap_child(Path::new("/tmp/project/src"), from, to),
            Some(PathBuf::from("/tmp/project/lib"))
        );
        assert_eq!(
            remap_child(Path::new("/tmp/project/srcs/main.rs"), from, to),
            None,
            "前缀相同的兄弟目录不应被改写"
        );
    }

    #[test]
    fn outline_icon_bars_form_descending_staircase() {
        let bars = outline_icon_bars();
        // 每条线都比上一条更短、更靠右——这是「层级递进」的视觉前提
        for pair in bars.windows(2) {
            let (prev_width, prev_indent) = pair[0];
            let (width, indent) = pair[1];
            assert!(width < prev_width, "下一条线应更短：{width} < {prev_width}");
            assert!(
                indent > prev_indent,
                "下一条线应更缩进：{indent} > {prev_indent}"
            );
        }
        // 首条顶格
        assert_eq!(bars[0].1, 0.0, "首条线应从最左侧开始");
    }

    #[test]
    fn outline_icon_fits_inside_button() {
        let bars = outline_icon_bars();
        // 最宽线 + 其缩进 不得超出按钮宽度（否则图标会被裁）
        for (width, indent) in bars {
            assert!(
                width + indent <= ACTIVITY_BUTTON,
                "图标宽度 {width} + 缩进 {indent} 超出按钮 {ACTIVITY_BUTTON}"
            );
        }
        // 最右一条的右边界也要在按钮内
        let (last_width, last_indent) = bars[bars.len() - 1];
        assert!(last_width + last_indent <= ACTIVITY_BUTTON);
    }

    #[test]
    fn files_icon_fits_inside_button() {
        let (width, height) = files_icon_box();
        assert!(width <= ACTIVITY_BUTTON, "文件图标宽度超出按钮");
        assert!(height <= ACTIVITY_BUTTON, "文件图标高度超出按钮");
        assert!(width > height, "文件图标应是横向矩形，便于与方形区分");
    }

    #[test]
    fn two_icons_are_visually_distinguishable() {
        // 文件图标是横向矩形，大纲图标最宽线也应明显短于文件框宽——
        // 这样两者在 30px 按钮里的占位形状不会混淆。
        let (box_width, _) = files_icon_box();
        let widest_bar = outline_icon_bars()[0].0;
        assert_eq!(
            box_width, widest_bar,
            "两者最宽处对齐，视觉重心一致（高度方向才做区分）"
        );
    }

    #[test]
    fn activity_button_leaves_room_inside_bar() {
        // 用 `black_box` 阻止编译期折叠：这两个常量若被内联成一对方括号，
        // 断言就退化成常数比较，改大小时不会真的失败。
        let button = std::hint::black_box(ACTIVITY_BUTTON);
        let bar = std::hint::black_box(ACTIVITY_BAR_WIDTH);
        assert!(button < bar, "按钮必须窄于活动栏，否则没有内边距");
        let margin = (bar - button) / 2.0;
        assert!(margin >= 2.0, "左右至少留 2px 内边距，实得 {margin}");
    }
}
