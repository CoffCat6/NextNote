//! Git 输出数据模型（纯数据，供 UI 与执行层共用）。

use std::path::PathBuf;

/// 工作区多步操作的当前状态（由 porcelain 头与 `.git` 结构共同判断）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeState {
    /// 正常状态。
    None,
    /// 正在合并。
    Merge,
    /// 正在 rebase。
    Rebase,
    /// 正在 cherry-pick。
    CherryPick,
    /// 正在 revert。
    Revert,
    /// 正在 bisect。
    Bisect,
}

impl MergeState {
    pub fn is_active(self) -> bool {
        !matches!(self, MergeState::None)
    }

    /// 中文状态标签，用于面板进行中提示。
    pub fn label(self) -> &'static str {
        match self {
            MergeState::None => "",
            MergeState::Merge => "合并中",
            MergeState::Rebase => "rebase 中",
            MergeState::CherryPick => "cherry-pick 中",
            MergeState::Revert => "revert 中",
            MergeState::Bisect => "bisect 中",
        }
    }
}

/// 文件状态字母对应的语义。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusKind {
    Unmodified,
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Unmerged,
    Untracked,
    Ignored,
}

impl StatusKind {
    /// 单字母（Git `?/!/1/2/u` 前缀，即列表里展示的第 0 列）。
    pub fn letter(self) -> char {
        match self {
            StatusKind::Unmodified => '.',
            StatusKind::Added => 'A',
            StatusKind::Modified => 'M',
            StatusKind::Deleted => 'D',
            StatusKind::Renamed => 'R',
            StatusKind::Copied => 'C',
            StatusKind::TypeChanged => 'T',
            StatusKind::Unmerged => 'U',
            StatusKind::Untracked => '?',
            StatusKind::Ignored => '!',
        }
    }

    /// 中文标签，用于分组与提示。
    pub fn label(self) -> &'static str {
        match self {
            StatusKind::Unmodified => "未修改",
            StatusKind::Added => "新增",
            StatusKind::Modified => "修改",
            StatusKind::Deleted => "删除",
            StatusKind::Renamed => "重命名",
            StatusKind::Copied => "复制",
            StatusKind::TypeChanged => "类型变更",
            StatusKind::Unmerged => "冲突",
            StatusKind::Untracked => "未跟踪",
            StatusKind::Ignored => "已忽略",
        }
    }
}

/// 单个文件的状态：一行记录一个路径，可能同时有「暂存区」与「工作区」两态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    /// 目标路径（rename/copy 时为改名后的路径）。
    pub path: PathBuf,
    /// rename/copy 的源路径。
    pub orig_path: Option<PathBuf>,
    /// 暂存区状态（index）。
    pub index: Option<StatusKind>,
    /// 工作区状态（worktree）。
    pub worktree: Option<StatusKind>,
}

impl FileEntry {
    /// 是否在暂存区有内容（全部暂存 / 取消暂存分组用）。
    pub fn is_staged(&self) -> bool {
        self.index
            .is_some_and(|kind| !matches!(kind, StatusKind::Unmodified))
    }

    /// 是否在工作区有未暂存改动（「更改」分组用）。
    pub fn has_unstaged_changes(&self) -> bool {
        self.worktree
            .is_some_and(|kind| !matches!(kind, StatusKind::Unmodified))
    }

    /// 是否未跟踪（新文件尚未 `git add`）。
    pub fn is_untracked(&self) -> bool {
        matches!(self.worktree, Some(StatusKind::Untracked))
    }

    /// 一个汇总状态字母：优先暂存区，其次工作区（`1 XY` 里 X 优先于 Y）。
    pub fn status_letter(&self) -> char {
        if let Some(index) = self.index {
            return index.letter();
        }
        if let Some(worktree) = self.worktree {
            return worktree.letter();
        }
        '.'
    }
}

/// 当前分支信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchStatus {
    /// HEAD 指向的分支名；detached 时为 `None`。
    pub head: Option<String>,
    /// 上游分支（如 `origin/main`）。
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// detached HEAD。
    pub detached: bool,
    /// 尚无任何提交（新仓库首次 commit 前）。
    pub unborn: bool,
}

impl BranchStatus {
    /// 展示用的分支标签（detached / 未出生时另显）。
    pub fn label(&self) -> String {
        match self.head.as_deref() {
            None if self.detached => "(detached)".into(),
            None if self.unborn => "(initial)".into(),
            Some(head) => head.to_string(),
            None => String::new(),
        }
    }
}

/// 一次 `git status --porcelain=v2` 的完整快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoStatus {
    pub branch: BranchStatus,
    pub entries: Vec<FileEntry>,
    pub merge_state: MergeState,
    /// 因条目上限被截断（UI 显示「已截断」提示）。
    pub truncated: bool,
}

impl RepoStatus {
    /// 是否干净：无跟踪文件处于非未修改 / 未暂存状态，且无未跟踪文件。
    pub fn is_clean(&self) -> bool {
        self.entries.iter().all(|entry| {
            entry.index.is_none_or(|k| k == StatusKind::Unmodified)
                && entry.worktree.is_none_or(|k| k == StatusKind::Unmodified)
        })
    }

    /// 已暂存的文件数。
    pub fn staged_count(&self) -> usize {
        self.entries.iter().filter(|e| e.is_staged()).count()
    }

    /// 工作区有未暂存改动的文件数（排除未跟踪）。
    pub fn unstaged_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| e.has_unstaged_changes() && !e.is_untracked())
            .count()
    }

    /// 是否有未解决的合并冲突。
    pub fn has_conflicts(&self) -> bool {
        self.entries.iter().any(|entry| {
            entry.index == Some(StatusKind::Unmerged)
                || entry.worktree == Some(StatusKind::Unmerged)
        })
    }

    /// 未跟踪文件数。
    pub fn untracked_count(&self) -> usize {
        self.entries.iter().filter(|e| e.is_untracked()).count()
    }
}

/// unified diff 中的单行：`+/-/空格` 三种语义，配新旧行号。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub tag: DiffTag,
    /// 新文件中的行号（1 起；删除行为 None）。
    pub new_line: Option<usize>,
    /// 旧文件中的行号（1 起；新增行为 None）。
    pub old_line: Option<usize>,
    pub text: String,
    /// 该行后紧跟 `\ No newline at end of file`（原文件末行无换行）。
    pub no_newline: bool,
}

/// unified diff 的一个 hunk（`@@ ... @@` 到下一个 `@@` 或文件末尾）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffHunk {
    pub old_start: usize,
    pub new_start: usize,
    pub lines: Vec<DiffLine>,
}

/// 一个文件的统一差异。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffFile {
    /// `diff --git` 里的新路径（工作区路径）。
    pub path: PathBuf,
    /// rename/copy 时的旧路径。
    pub old_path: Option<PathBuf>,
    /// 二进制文件（无逐行差异，只有一行提示）。
    pub binary: bool,
    pub hunks: Vec<DiffHunk>,
}

impl DiffFile {
    pub fn is_empty(&self) -> bool {
        self.hunks.is_empty() && !self.binary
    }

    pub fn added(&self) -> usize {
        self.hunks
            .iter()
            .map(|h| h.lines.iter().filter(|l| l.tag == DiffTag::Insert).count())
            .sum()
    }

    pub fn removed(&self) -> usize {
        self.hunks
            .iter()
            .map(|h| h.lines.iter().filter(|l| l.tag == DiffTag::Delete).count())
            .sum()
    }
}

/// diff 行语义。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffTag {
    Equal,
    Insert,
    Delete,
    /// 二进制文件差异提示（无行号）。
    Binary,
}

/// `git log` 一条记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    pub id: String,
    pub short_id: String,
    pub author_name: String,
    /// 提交人邮箱（展示 / 复制用；旧调用可留空）。
    pub author_email: String,
    /// ISO8601 提交时间。
    pub author_date_iso: String,
    pub subject: String,
    /// tag / 分支指针对本提交的引用（如 `main`、`tag: v1`）。
    pub refs: Vec<String>,
    /// 该提交相对第一父的新增 / 删除行数。
    pub added: u32,
    pub removed: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_state_labels() {
        assert_eq!(MergeState::None.label(), "");
        assert_eq!(MergeState::Merge.label(), "合并中");
        assert_eq!(MergeState::Rebase.label(), "rebase 中");
        assert!(MergeState::CherryPick.is_active());
        assert!(!MergeState::None.is_active());
    }
}
