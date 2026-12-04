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
    /// 固定标签：始终排在未固定标签之前，拖拽不能跨越 pin 区边界。
    pub pinned: bool,
}

impl<T> TabEntry<T> {
    pub fn new(path: Option<PathBuf>, item: T) -> Self {
        Self {
            path,
            item,
            pinned: false,
        }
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

    /// pin 区长度（固定标签数）；它们始终占据 `0..pin_count()`。
    pub fn pin_count(&self) -> usize {
        self.entries.iter().take_while(|entry| entry.pinned).count()
    }

    /// 该标签是否固定。
    pub fn is_pinned(&self, index: usize) -> bool {
        self.entries.get(index).is_some_and(|entry| entry.pinned)
    }

    /// 固定 / 取消固定指定标签，并把该标签移到对应区的末尾。
    ///
    /// 固定后落在 pin 区末尾（固定的先后顺序即显示顺序），取消固定后落在
    /// 未固定区开头，符合「取消固定后仍留在附近」的直觉。返回是否发生变化。
    pub fn set_pinned(&mut self, index: usize, pinned: bool) -> bool {
        let len = self.entries.len();
        if index >= len || self.entries[index].pinned == pinned {
            return false;
        }
        let was_active = self.active == index;
        let active_after_remove = if index < self.active {
            self.active - 1
        } else {
            self.active
        };
        let pin_count_before = self.pin_count();
        // 目标位置是「最终数组里的下标」：
        //   固定   → 排在现有全部固定标签之后 → 下标 = pin_count_before
        //   取消固定 → 排在全部固定标签之后（即未固定区开头）→ 下标 = pin_count_before - 1
        //             （自己原本是固定标签，移出后 pin 区少一个）
        let target = if pinned {
            pin_count_before
        } else {
            pin_count_before.saturating_sub(1)
        };
        // target 就是「remove 之后数组里的插入下标」，无需再补偿偏移：
        // pin_count_before 计的是移除前的固定标签数，而被插入的标签此刻尚未进入数组。
        let insert_at = target;
        let mut entry = self.entries.remove(index);
        entry.pinned = pinned;
        let insert_at = insert_at.min(self.entries.len());
        self.entries.insert(insert_at, entry);
        self.active = if was_active {
            insert_at
        } else if insert_at <= active_after_remove {
            active_after_remove + 1
        } else {
            active_after_remove
        };
        true
    }

    /// 切换指定标签的固定状态。
    pub fn toggle_pinned(&mut self, index: usize) -> bool {
        let pinned = self.is_pinned(index);
        self.set_pinned(index, !pinned)
    }

    /// 把 `from` 的标签移动到 `to`（拖拽排序）；返回是否真的移动。
    ///
    /// 活动索引跟随原标签：活动标签被拖走时活动索引更新为新位置。
    /// 固定标签与未固定标签不能互相跨越（各自只在所属区内排序）。
    pub fn reorder(&mut self, from: usize, to: usize) -> bool {
        let len = self.entries.len();
        if from >= len || to >= len || from == to {
            return false;
        }
        // pin 区边界：移动源与目标必须同属一个区
        let pin_count = self.pin_count();
        let from_pinned = from < pin_count;
        let to_pinned = to < pin_count;
        if from_pinned != to_pinned {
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

    #[test]
    fn pin_moves_tab_to_pin_zone_and_keeps_active() {
        let mut tabs = set(&["a", "b", "c"]);
        // 当前活动是 c（索引 2）
        assert_eq!(tabs.active_index(), 2);

        // 固定 b（索引 1）：移到 pin 区末尾（位置 0），活动仍是 c
        assert!(tabs.set_pinned(1, true));
        assert_eq!(names(&tabs), vec!["b", "a", "c"]);
        assert_eq!(tabs.pin_count(), 1);
        assert_eq!(tabs.active_item(), Some(&2), "活动标签身份不变");

        // 再固定 c：移到 pin 区末尾（位置 1）
        assert!(tabs.set_pinned(2, true));
        assert_eq!(names(&tabs), vec!["b", "c", "a"]);
        assert_eq!(tabs.pin_count(), 2);
        assert_eq!(tabs.active_item(), Some(&2), "c 仍是活动标签，只是换了位置");
        assert_eq!(tabs.active_index(), 1);
    }

    #[test]
    fn pin_order_follows_pinning_sequence() {
        let mut tabs = set(&["a", "b", "c", "d"]);
        // 固定顺序 c → a：pin 区应为 [c, a]
        let idx = |tabs: &TabSet<u32>, name: &str| {
            tabs.iter()
                .position(|e| e.path.as_deref() == Some(Path::new(name)))
                .expect("标签应存在")
        };
        let c = idx(&tabs, "c");
        tabs.set_pinned(c, true);
        let a = idx(&tabs, "a"); // 固定 c 后下标已变，按名字重新定位
        tabs.set_pinned(a, true);
        assert_eq!(names(&tabs), vec!["c", "a", "b", "d"]);
        assert_eq!(tabs.pin_count(), 2);
        assert!(tabs.is_pinned(0) && tabs.is_pinned(1));
        assert!(!tabs.is_pinned(2));
    }

    #[test]
    fn unpin_drops_tab_to_unpinned_zone_head() {
        let mut tabs = set(&["a", "b", "c"]);
        tabs.set_pinned(0, true);
        tabs.set_pinned(1, true);
        assert_eq!(names(&tabs), vec!["a", "b", "c"]);
        assert_eq!(tabs.pin_count(), 2);

        // 取消固定 a：应落在未固定区开头（b 之后）
        assert!(tabs.set_pinned(0, false));
        assert_eq!(names(&tabs), vec!["b", "a", "c"]);
        assert_eq!(tabs.pin_count(), 1);
    }

    #[test]
    fn reorder_cannot_cross_pin_boundary() {
        let mut tabs = set(&["a", "b", "c"]);
        tabs.set_pinned(0, true);
        // 此时 [a(pin), b, c]
        assert_eq!(tabs.pin_count(), 1);

        // 把未固定的 c 拖到 pin 区（位置 0）：应被拒绝
        assert!(!tabs.reorder(2, 0), "未固定标签不能拖入 pin 区");
        // 把固定的 a 拖到未固定区（位置 2）：应被拒绝
        assert!(!tabs.reorder(0, 2), "固定标签不能拖出 pin 区");
        assert_eq!(names(&tabs), vec!["a", "b", "c"], "顺序未变");

        // 区内排序仍然可以
        assert!(tabs.reorder(1, 2), "未固定区内可以排序");
        assert_eq!(names(&tabs), vec!["a", "c", "b"]);
    }

    #[test]
    fn set_pinned_is_idempotent() {
        let mut tabs = set(&["a", "b"]);
        assert!(tabs.set_pinned(0, true));
        assert!(!tabs.set_pinned(0, true), "重复固定应无变化");
        assert!(!tabs.set_pinned(5, true), "越界应无变化");
    }
}
