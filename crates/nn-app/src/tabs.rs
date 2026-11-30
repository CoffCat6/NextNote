//! 标签集合模型（无 GPUI，headless 可测）。
//!
//! 只负责**顺序、路径、活动索引**这三件事，编辑器实体由 app 层（`main.rs`）
//! 作为泛型 `T` 挂进来。把"关闭当前标签后该激活谁""重复打开同一文件要
//! 聚焦已有标签"这类容易出错的规则收敛在这里，UI 层只做展示与转发。
//!
//! 约定：
//! * `path == None` 表示未命名标签（不参与去重）
//! * 路径去重走 [`nn_platform::normalize_path_key`]，与最近文件一致
//!   （Windows / macOS 大小写不敏感文件系统上同文件不同写法视为同一路径）
//! * 空集合时 `active_index()` 返回 0，但 [`TabSet::active`] 返回 `None`

use std::path::{Path, PathBuf};

use nn_platform::normalize_path_key;

/// 一个标签：路径 + 由调用方持有的任意载荷（app 层为编辑器实体）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabEntry<T> {
    pub path: Option<PathBuf>,
    pub item: T,
}

impl<T> TabEntry<T> {
    pub fn new(path: Option<PathBuf>, item: T) -> Self {
        Self { path, item }
    }
}

/// 打开标签的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenOutcome {
    /// 该路径已打开：聚焦已有标签（索引不变）。
    Activated(usize),
    /// 新插入到末尾并激活。
    Inserted(usize),
}

/// 有序标签集合 + 活动索引。
#[derive(Debug, Clone)]
pub struct TabSet<T> {
    entries: Vec<TabEntry<T>>,
    active: usize,
}

impl<T> Default for TabSet<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> TabSet<T> {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            active: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 活动索引；空集合时为 0（调用方应先看 [`Self::is_empty`]）。
    pub fn active_index(&self) -> usize {
        self.active
    }

    /// 活动标签；空集合时为 `None`。
    pub fn active(&self) -> Option<&TabEntry<T>> {
        self.entries.get(self.active)
    }

    /// 活动标签载荷；空集合时为 `None`。
    pub fn active_item(&self) -> Option<&T> {
        self.active().map(|entry| &entry.item)
    }

    pub fn get(&self, index: usize) -> Option<&TabEntry<T>> {
        self.entries.get(index)
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut TabEntry<T>> {
        self.entries.get_mut(index)
    }

    pub fn iter(&self) -> impl Iterator<Item = &TabEntry<T>> {
        self.entries.iter()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut TabEntry<T>> {
        self.entries.iter_mut()
    }

    pub fn path(&self, index: usize) -> Option<&Path> {
        self.entries.get(index)?.path.as_deref()
    }

    /// 按路径查找已打开的标签（未命名标签跳过）。
    pub fn find_path(&self, path: &Path) -> Option<usize> {
        let key = normalize_path_key(path);
        self.entries.iter().position(|entry| {
            entry
                .path
                .as_deref()
                .is_some_and(|p| normalize_path_key(p) == key)
        })
    }

    /// 末尾追加标签并激活。
    pub fn push(&mut self, path: Option<PathBuf>, item: T) -> usize {
        self.entries.push(TabEntry::new(path, item));
        self.active = self.entries.len() - 1;
        self.active
    }

    /// 打开一个路径：已打开则聚焦，否则追加。
    pub fn open(&mut self, path: PathBuf, make_item: impl FnOnce() -> T) -> OpenOutcome {
        if let Some(index) = self.find_path(&path) {
            self.activate(index);
            return OpenOutcome::Activated(index);
        }
        let item = make_item();
        OpenOutcome::Inserted(self.push(Some(path), item))
    }

    /// 激活指定标签；越界返回 false 且不改动活动索引。
    pub fn activate(&mut self, index: usize) -> bool {
        if index < self.entries.len() {
            self.active = index;
            true
        } else {
            false
        }
    }

    /// 激活相邻标签（`delta = ±1`，循环）；空集合返回 false。
    pub fn activate_relative(&mut self, delta: isize) -> bool {
        let len = self.entries.len();
        if len == 0 {
            return false;
        }
        let len_i = len as isize;
        let next = ((self.active as isize + delta) % len_i + len_i) % len_i;
        self.active = next as usize;
        true
    }

    /// 移除标签并返回新的活动索引（空集合时返回 `None`）。
    ///
    /// 规则：活动标签被关闭后优先激活"顶上来"的后一个，已是最后一个则
    /// 激活前一个；关闭非活动标签且位于其前时活动索引前移。
    pub fn remove(&mut self, index: usize) -> Option<usize> {
        if index >= self.entries.len() {
            return self.active_opt();
        }
        self.entries.remove(index);
        if self.entries.is_empty() {
            self.active = 0;
            return None;
        }
        if index < self.active {
            self.active -= 1;
        } else if self.active >= self.entries.len() {
            self.active = self.entries.len() - 1;
        }
        Some(self.active)
    }

    /// 把 `from` 的标签移动到 `to`（拖拽排序）；返回是否真的移动。
    ///
    /// 活动索引跟随原标签：活动标签被拖走时活动索引更新为新位置。
    pub fn reorder(&mut self, from: usize, to: usize) -> bool {
        let len = self.entries.len();
        if from >= len || to >= len || from == to {
            return false;
        }
        let entry = self.entries.remove(from);
        self.entries.insert(to, entry);
        self.active = if self.active == from {
            to
        } else if from < self.active {
            if to >= self.active {
                self.active - 1
            } else {
                self.active
            }
        } else if to <= self.active {
            self.active + 1
        } else {
            self.active
        };
        true
    }

    fn active_opt(&self) -> Option<usize> {
        (!self.entries.is_empty()).then_some(self.active)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(paths: &[&str]) -> TabSet<u32> {
        let mut tabs = TabSet::new();
        for (i, path) in paths.iter().enumerate() {
            tabs.push(Some(PathBuf::from(path)), i as u32);
        }
        tabs
    }

    fn names(tabs: &TabSet<u32>) -> Vec<&str> {
        tabs.iter()
            .map(|entry| entry.path.as_deref().and_then(Path::to_str).unwrap_or("?"))
            .collect()
    }

    #[test]
    fn push_activates_new_tab_and_keeps_order() {
        let tabs = set(&["a", "b", "c"]);
        assert_eq!(tabs.len(), 3);
        assert_eq!(tabs.active_index(), 2);
        assert_eq!(tabs.active_item(), Some(&2));
        assert_eq!(tabs.path(0), Some(Path::new("a")));
        assert_eq!(tabs.path(2), Some(Path::new("c")));
    }

    #[test]
    fn open_existing_path_activates_instead_of_duplicating() {
        let mut tabs = set(&["a", "b"]);
        assert_eq!(
            tabs.open(PathBuf::from("a"), || 9),
            OpenOutcome::Activated(0)
        );
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs.active_index(), 0);
        // 未真正构造载荷
        assert_eq!(tabs.active_item(), Some(&0));
    }

    #[test]
    fn open_new_path_appends_and_activates() {
        let mut tabs = set(&["a"]);
        assert_eq!(
            tabs.open(PathBuf::from("b"), || 7),
            OpenOutcome::Inserted(1)
        );
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs.active_index(), 1);
        assert_eq!(tabs.active_item(), Some(&7));
    }

    #[test]
    fn untitled_tabs_never_deduplicate() {
        let mut tabs = TabSet::new();
        tabs.push(None, 1);
        tabs.push(None, 2);
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs.find_path(Path::new("")), None);
    }

    #[test]
    fn removing_before_active_shifts_active_down() {
        let mut tabs = set(&["a", "b", "c"]);
        tabs.activate(2);
        assert_eq!(tabs.remove(0), Some(1));
        assert_eq!(tabs.active_index(), 1);
        assert_eq!(tabs.path(1), Some(Path::new("c")));
        assert_eq!(tabs.active_item(), Some(&2));
    }

    #[test]
    fn removing_active_activates_the_tab_that_moved_into_its_slot() {
        let mut tabs = set(&["a", "b", "c"]);
        tabs.activate(1);
        assert_eq!(tabs.remove(1), Some(1));
        assert_eq!(tabs.active_index(), 1);
        assert_eq!(tabs.active_item(), Some(&2));
    }

    #[test]
    fn removing_last_active_falls_back_to_previous() {
        let mut tabs = set(&["a", "b", "c"]);
        assert_eq!(tabs.remove(2), Some(1));
        assert_eq!(tabs.active_item(), Some(&1));
    }

    #[test]
    fn removing_after_active_keeps_active() {
        let mut tabs = set(&["a", "b", "c"]);
        tabs.activate(0);
        assert_eq!(tabs.remove(2), Some(0));
        assert_eq!(tabs.active_index(), 0);
        assert_eq!(tabs.len(), 2);
    }

    #[test]
    fn removing_everything_leaves_no_active() {
        let mut tabs = set(&["only"]);
        assert_eq!(tabs.remove(0), None);
        assert!(tabs.is_empty());
        assert_eq!(tabs.active_item(), None);
        // 空集合上的越界移除不 panic
        assert_eq!(tabs.remove(5), None);
    }

    #[test]
    fn out_of_range_activate_is_rejected() {
        let mut tabs = set(&["a", "b"]);
        assert!(tabs.activate(1));
        assert!(!tabs.activate(2));
        assert_eq!(tabs.active_index(), 1);
    }

    #[test]
    fn activate_relative_wraps_in_both_directions() {
        let mut tabs = set(&["a", "b", "c"]);
        tabs.activate(0);
        assert!(tabs.activate_relative(-1));
        assert_eq!(tabs.active_index(), 2);
        assert!(tabs.activate_relative(1));
        assert_eq!(tabs.active_index(), 0);
    }

    #[test]
    fn find_path_matches_the_same_path() {
        let mut tabs = TabSet::new();
        tabs.push(Some(PathBuf::from("/tmp/note.md")), 1);
        assert_eq!(tabs.find_path(Path::new("/tmp/note.md")), Some(0));
        assert_eq!(tabs.find_path(Path::new("/tmp/other.md")), None);
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    fn find_path_ignores_case_on_case_insensitive_filesystems() {
        let mut tabs = TabSet::new();
        tabs.push(Some(PathBuf::from("/tmp/Note.md")), 1);
        assert_eq!(tabs.find_path(Path::new("/tmp/note.md")), Some(0));
    }

    #[test]
    fn move_reorders_entries_and_tracks_active() {
        // 0 1 2（活动 2）：把 0 拖到末尾 -> 1 2 0，活动标签原位前移到 1
        let mut tabs = set(&["a", "b", "c"]);
        tabs.activate(2);
        assert!(tabs.reorder(0, 2));
        assert_eq!(names(&tabs), vec!["b", "c", "a"]);
        assert_eq!(tabs.active_index(), 1);

        // 把活动标签本身拖走
        let mut tabs = set(&["a", "b", "c"]);
        tabs.activate(1);
        assert!(tabs.reorder(1, 0));
        assert_eq!(names(&tabs), vec!["b", "a", "c"]);
        assert_eq!(tabs.active_index(), 0);

        // 非活动标签从后往前拖：位于活动之后的标签前移，活动索引 +1 修正
        let mut tabs = set(&["a", "b", "c"]);
        tabs.activate(0);
        assert!(tabs.reorder(2, 0));
        assert_eq!(names(&tabs), vec!["c", "a", "b"]);
        assert_eq!(tabs.active_index(), 1);
    }

    #[test]
    fn move_rejects_out_of_range_and_noop() {
        let mut tabs = set(&["a", "b"]);
        assert!(!tabs.reorder(0, 0));
        assert!(!tabs.reorder(5, 0));
        assert!(!tabs.reorder(0, 5));
        assert_eq!(names(&tabs), vec!["a", "b"]);
        assert_eq!(tabs.active_index(), 1);
    }
}
