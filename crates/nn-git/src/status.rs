//! 解析 `git status --porcelain=v2 --branch -z` 输出。
//!
//! `-z` 下所有记录以 NUL 分隔；`core.quotepath=false` 下路径不转义。
//! 记录形如：
//! ```text
//! # branch.head main\0
//! # branch.upstream origin/main\0
//! # branch.ab +2 -3\0
//! 1 XY sub mH mI mW hH hI path\0       （XY = index 字母 + worktree 字母）
//! 2 XY sub mH mI mW hH hI score path\0<orig>\0   （rename/copy）
//! u XY sub m1 m2 m3 mW h1 h2 h3 path\0            （冲突）
//! ? path\0                                        （未跟踪）
//! ```
//! 无 NUL 时按行解析（兼容不带 `-z` 的人工调用）。

use std::path::{Path, PathBuf};

use crate::error::GitError;
use crate::model::{BranchStatus, FileEntry, MergeState, RepoStatus, StatusKind};

/// 解析 porcelain v2 状态输出。
pub fn parse_status_v2(output: &[u8]) -> Result<RepoStatus, GitError> {
    let text = String::from_utf8_lossy(output);
    let use_nul = text.contains('\0');
    let fields: Vec<&str> = if use_nul {
        text.split('\0').filter(|f| !f.is_empty()).collect()
    } else {
        text.lines().collect()
    };

    let mut branch = BranchStatus {
        head: None,
        upstream: None,
        ahead: 0,
        behind: 0,
        detached: false,
        unborn: false,
    };
    let mut entries: Vec<FileEntry> = Vec::new();
    let mut merge_state = MergeState::None;

    let mut i = 0;
    while i < fields.len() {
        let field = fields[i];
        if let Some(rest) = field.strip_prefix("# branch.head ") {
            let head = rest.trim().to_string();
            if head == "(detached)" {
                branch.detached = true;
            } else if head == "(initial)" {
                branch.unborn = true;
            } else {
                branch.head = Some(head);
            }
        } else if let Some(rest) = field.strip_prefix("# branch.upstream ") {
            branch.upstream = Some(rest.trim().to_string());
        } else if let Some(rest) = field.strip_prefix("# branch.ab ") {
            parse_ab(rest.trim(), &mut branch);
        } else if let Some(rest) = field.strip_prefix("# branch.ahead ") {
            if let Ok(n) = rest.trim().parse::<u32>() {
                branch.ahead = branch.ahead.max(n);
            }
        } else if let Some(rest) = field.strip_prefix("# branch.behind ") {
            if let Ok(n) = rest.trim().parse::<u32>() {
                branch.behind = branch.behind.max(n);
            }
        } else if let Some(rest) = field.strip_prefix("u ") {
            // 冲突记录：`XY sub m1 m2 m3 mW h1 h2 h3 path`（XY 后 8 个字段）。
            let path = split_after_nums(rest.get(2..).unwrap_or(""), CONFLICT_NUM_FIELDS);
            entries.push(FileEntry {
                path: PathBuf::from(path),
                orig_path: None,
                index: Some(StatusKind::Unmerged),
                worktree: Some(StatusKind::Unmerged),
            });
            merge_state = MergeState::Merge;
        } else if field.starts_with('?') {
            let path = field
                .strip_prefix('?')
                .map(str::trim_start)
                .unwrap_or_default();
            entries.push(FileEntry {
                path: PathBuf::from(path),
                orig_path: None,
                index: None,
                worktree: Some(StatusKind::Untracked),
            });
        } else if field.starts_with('!') {
            let path = field
                .strip_prefix('!')
                .map(str::trim_start)
                .unwrap_or_default();
            entries.push(FileEntry {
                path: PathBuf::from(path),
                orig_path: None,
                index: None,
                worktree: Some(StatusKind::Ignored),
            });
        } else if let Some(rest) = field.strip_prefix("1 ") {
            let (index, worktree) = xy_kinds(rest);
            let path = split_after_nums(&rest[3..], STATUS_NUM_FIELDS);
            entries.push(FileEntry {
                path: PathBuf::from(path),
                orig_path: None,
                index,
                worktree,
            });
        } else if let Some(rest) = field.strip_prefix("2 ") {
            let (index, worktree) = xy_kinds(rest);
            let path = split_after_nums(&rest[3..], RENAME_NUM_FIELDS);
            // rename/copy 的源路径在 NUL 模式下是紧随其后的独立字段。
            let mut orig_path = None;
            if use_nul
                && i + 1 < fields.len()
                && !is_record_start(fields[i + 1])
                && !fields[i + 1].starts_with('#')
            {
                orig_path = Some(PathBuf::from(fields[i + 1]));
                i += 1;
            }
            entries.push(FileEntry {
                path: PathBuf::from(path),
                orig_path,
                index,
                worktree,
            });
        }
        i += 1;
    }

    if entries.len() > MAX_ENTRIES {
        entries.truncate(MAX_ENTRIES);
        return Ok(RepoStatus {
            branch,
            entries,
            merge_state,
            truncated: true,
        });
    }

    Ok(RepoStatus {
        branch,
        entries,
        merge_state,
        truncated: false,
    })
}

/// 探测工作区是否处于多步操作中（rebase / cherry-pick / revert / merge / bisect）。
///
/// porcelain 只能反映“有冲突的 merge”；无冲突的 rebase / cherry-pick / revert
/// 需直接看 `.git` 结构，故本函数探测 `.git` 下的标记文件。
pub fn detect_merge_state(root: &Path) -> MergeState {
    let git_dir = resolve_git_dir(root);
    if !git_dir.exists() {
        return MergeState::None;
    }
    // rebase 优先（rebase 过程中可能同时存在 MERGE_HEAD）。
    if git_dir.join("rebase-merge").exists() || git_dir.join("rebase-apply").exists() {
        return MergeState::Rebase;
    }
    if git_dir.join("CHERRY_PICK_HEAD").exists() {
        return MergeState::CherryPick;
    }
    if git_dir.join("REVERT_HEAD").exists() {
        return MergeState::Revert;
    }
    if git_dir.join("MERGE_HEAD").exists() {
        return MergeState::Merge;
    }
    if git_dir.join("BISECT_START").exists() {
        return MergeState::Bisect;
    }
    MergeState::None
}

/// 解析 `.git` 目录：普通仓库是 `.git/`；worktree / submodule 可能是
/// 内容为 `gitdir: <path>` 的文件。
fn resolve_git_dir(root: &Path) -> PathBuf {
    let dot_git = root.join(".git");
    if dot_git.is_dir() {
        return dot_git;
    }
    if dot_git.is_file()
        && let Ok(content) = std::fs::read_to_string(&dot_git)
        && let Some(rest) = content.trim().strip_prefix("gitdir:")
    {
        let p = PathBuf::from(rest.trim());
        return if p.is_absolute() { p } else { root.join(p) };
    }
    dot_git
}

const STATUS_NUM_FIELDS: usize = 6; // sub + 5 个度量值
const RENAME_NUM_FIELDS: usize = 7; // 上面 6 个 + Xscore
const CONFLICT_NUM_FIELDS: usize = 8;
const MAX_ENTRIES: usize = 5000;

fn parse_ab(rest: &str, branch: &mut BranchStatus) {
    for token in rest.split_whitespace() {
        if let Some(n) = token.strip_prefix('+').and_then(|n| n.parse::<u32>().ok()) {
            branch.ahead = branch.ahead.max(n);
        } else if let Some(n) = token.strip_prefix('-').and_then(|n| n.parse::<u32>().ok()) {
            branch.behind = branch.behind.max(n);
        }
    }
}

/// 前 `n` 个空白分隔 token 视为数值字段；剩余原文（含原始空白）即路径。
///
/// `-z` 下路径是同一记录字段内的原生字符串，必须原样保留——含连续空格 /
/// 首尾空格的文件名不能被 `split_whitespace` 重拼改写，否则后续 stage /
/// discard 传回的路径与仓库失配。
fn split_after_nums(s: &str, n: usize) -> &str {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut skipped = 0;
    while i < bytes.len() && skipped < n {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        skipped += 1;
    }
    s[i..].trim_start()
}

fn xy_kinds(rest: &str) -> (Option<StatusKind>, Option<StatusKind>) {
    let bytes = rest.as_bytes();
    (
        char_kind(bytes.first().copied()),
        char_kind(bytes.get(1).copied()),
    )
}

fn char_kind(c: Option<u8>) -> Option<StatusKind> {
    match c {
        Some(b'.') => None,
        Some(b'M') => Some(StatusKind::Modified),
        Some(b'A') => Some(StatusKind::Added),
        Some(b'D') => Some(StatusKind::Deleted),
        Some(b'R') => Some(StatusKind::Renamed),
        Some(b'C') => Some(StatusKind::Copied),
        Some(b'T') => Some(StatusKind::TypeChanged),
        Some(b'U') => Some(StatusKind::Unmerged),
        _ => None,
    }
}

/// 是否是下一条记录的开头（用于判断 rename 的源路径字段是否会误吞）。
fn is_record_start(s: &str) -> bool {
    s.starts_with("1 ")
        || s.starts_with("2 ")
        || s.starts_with("u ")
        || s.starts_with('?')
        || s.starts_with('!')
        || s.starts_with('#')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nul(fields: &[&str]) -> Vec<u8> {
        fields.join("\0").into_bytes()
    }

    #[test]
    fn parses_branch_header_and_plain_status() {
        let bytes = nul(&[
            "# branch.head main",
            "# branch.upstream origin/main",
            "# branch.ab +2 -3",
            "1 .M  M    0 0 0 0 0 src/main.rs",
        ]);
        let status = parse_status_v2(&bytes).unwrap();
        assert_eq!(status.branch.head.as_deref(), Some("main"));
        assert_eq!(status.branch.upstream.as_deref(), Some("origin/main"));
        assert_eq!(status.branch.ahead, 2);
        assert_eq!(status.branch.behind, 3);
        assert_eq!(status.entries.len(), 1);
        let e = &status.entries[0];
        assert_eq!(e.path, PathBuf::from("src/main.rs"));
        assert!(e.index.is_none(), "X='.' 表示暂存区无变化");
        assert_eq!(e.worktree, Some(StatusKind::Modified));
        assert!(!status.is_clean());
        assert_eq!(status.staged_count(), 0);
        assert_eq!(status.unstaged_count(), 1);
    }

    #[test]
    fn parses_staged_and_unstaged_and_untracked() {
        let bytes = nul(&[
            "1 M.  M    0 0 0 0 0 staged.txt",
            "1 .M  M    0 0 0 0 0 modified.txt",
            "1 A.  M    0 0 0 0 0 added.txt",
            "? untracked.txt",
        ]);
        let status = parse_status_v2(&bytes).unwrap();
        assert_eq!(status.staged_count(), 2);
        assert_eq!(status.unstaged_count(), 1);
        assert_eq!(status.untracked_count(), 1);
        assert!(!status.is_clean());
    }

    #[test]
    fn preserves_paths_with_consecutive_spaces() {
        // `-z` 下路径是原生字符串，含连续空格必须原样保留。
        let bytes = nul(&["1 .M  M    0 0 0 0 0 a  b.txt"]);
        let status = parse_status_v2(&bytes).unwrap();
        assert_eq!(status.entries[0].path, PathBuf::from("a  b.txt"));
    }

    #[test]
    fn parses_clean_repo() {
        let bytes = nul(&["# branch.head main"]);
        let status = parse_status_v2(&bytes).unwrap();
        assert!(status.is_clean(), "无条目 = 干净");
    }

    #[test]
    fn parses_rename_with_orig_path() {
        let bytes = nul(&["2 R.  R    0 0 0 0 0 100 new/name.rs", "old/name.rs"]);
        let status = parse_status_v2(&bytes).unwrap();
        assert_eq!(status.entries.len(), 1);
        let e = &status.entries[0];
        assert_eq!(e.path, PathBuf::from("new/name.rs"));
        assert_eq!(
            e.orig_path.as_deref(),
            Some(std::path::Path::new("old/name.rs"))
        );
        assert_eq!(e.index, Some(StatusKind::Renamed));
    }

    #[test]
    fn parses_conflict_and_merge_state() {
        let bytes = nul(&[
            "# branch.head main",
            "u UU N... 100644 100644 100644 100644 aaa1111 bbb2222 ccc3333 conflict.txt",
        ]);
        let status = parse_status_v2(&bytes).unwrap();
        assert_eq!(status.entries.len(), 1);
        assert_eq!(
            status.entries[0].path,
            PathBuf::from("conflict.txt"),
            "冲突路径不能被 blob hash 前缀污染"
        );
        assert_eq!(status.entries[0].worktree, Some(StatusKind::Unmerged));
        assert_eq!(status.entries[0].index, Some(StatusKind::Unmerged));
        assert!(status.merge_state.is_active());
    }

    #[test]
    fn detect_merge_state_from_git_markers() {
        let base = std::env::temp_dir().join(format!("nn-git-merge-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join(".git")).unwrap();

        assert_eq!(detect_merge_state(&base), MergeState::None);

        std::fs::write(base.join(".git/MERGE_HEAD"), "abc").unwrap();
        assert_eq!(detect_merge_state(&base), MergeState::Merge);
        std::fs::remove_file(base.join(".git/MERGE_HEAD")).unwrap();

        std::fs::write(base.join(".git/CHERRY_PICK_HEAD"), "abc").unwrap();
        assert_eq!(detect_merge_state(&base), MergeState::CherryPick);
        std::fs::remove_file(base.join(".git/CHERRY_PICK_HEAD")).unwrap();

        std::fs::write(base.join(".git/REVERT_HEAD"), "abc").unwrap();
        assert_eq!(detect_merge_state(&base), MergeState::Revert);
        std::fs::remove_file(base.join(".git/REVERT_HEAD")).unwrap();

        std::fs::create_dir_all(base.join(".git/rebase-merge")).unwrap();
        assert_eq!(detect_merge_state(&base), MergeState::Rebase);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn handles_detached_and_unborn() {
        let detached = nul(&["# branch.head (detached)"]);
        let s = parse_status_v2(&detached).unwrap();
        assert!(s.branch.detached);
        assert!(s.branch.head.is_none());
        assert_eq!(s.branch.label(), "(detached)");

        let unborn = nul(&["# branch.head (initial)"]);
        let s = parse_status_v2(&unborn).unwrap();
        assert!(s.branch.unborn);
        assert_eq!(s.branch.label(), "(initial)");
    }

    #[test]
    fn truncates_huge_repos() {
        let mut fields = vec!["# branch.head main".to_string()];
        for i in 0..(MAX_ENTRIES + 10) {
            fields.push(format!("1 .M  M    0 0 0 0 0 file_{i}.txt"));
        }
        let status = parse_status_v2(fields.join("\0").as_bytes()).unwrap();
        assert!(status.truncated);
        assert_eq!(status.entries.len(), MAX_ENTRIES);
    }

    #[test]
    fn empty_output_is_clean() {
        let status = parse_status_v2(b"").unwrap();
        assert!(status.is_clean());
    }
}
