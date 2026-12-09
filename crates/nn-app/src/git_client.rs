//! Git 执行层：把 `nn-git` 构造的命令真正跑起来。
//!
//! - `GitClient` 抽象，便于 `#[gpui::test]` / 单测用 `FakeGitClient` 注入固定结果；
//! - `CliGitClient` 用系统 `git` 子进程（不经过 shell），环境见 `nn_git::command`。
//! - 所有调用都是同步阻塞的；调用方（git_panel）负责放到后台线程。

use std::path::{Path, PathBuf};
use std::process::Command;

use nn_git::{
    BranchInfo, DiffFile, GitError, LogEntry, NumStat, RepoStatus, StashEntry, TagInfo, command,
    parse_branches, parse_log, parse_numstat, parse_stash_list, parse_status_v2, parse_tags,
    parse_unified_diff,
};

/// 一次刷新拿到的完整快照（仓库根 + 状态）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusSnapshot {
    pub repo_root: PathBuf,
    pub status: RepoStatus,
}

/// Git 只读操作抽象。
pub trait GitClient: Send + Sync {
    /// 从 `start` 向上找仓库并读取状态。
    fn refresh(&self, start: &Path) -> Result<StatusSnapshot, GitError>;
}

/// 只读浏览操作（diff / 历史 / 分支 / 行数统计）。
pub trait GitBrowser: Send + Sync {
    fn numstat(&self, root: &Path, cached: bool) -> Result<Vec<NumStat>, GitError>;
    fn diff(
        &self,
        root: &Path,
        paths: &[String],
        staged: bool,
        ignore_whitespace: bool,
    ) -> Result<Vec<DiffFile>, GitError>;
    fn show(&self, root: &Path, hash: &str) -> Result<Vec<DiffFile>, GitError>;
    fn log(&self, root: &Path, count: usize) -> Result<Vec<LogEntry>, GitError>;
    fn branches(&self, root: &Path) -> Result<Vec<BranchInfo>, GitError>;
    /// 完整提交 diff 原文（只读 diff 标签用）。
    fn show_text(&self, root: &Path, hash: &str) -> Result<String, GitError>;
    /// 提交内单文件 diff 原文。
    fn show_file_text(&self, root: &Path, hash: &str, path: &str) -> Result<String, GitError>;
    /// 工作区 / 暂存区 diff 原文（可忽略空白）。
    fn diff_text(
        &self,
        root: &Path,
        paths: &[String],
        staged: bool,
        ignore_whitespace: bool,
    ) -> Result<String, GitError>;
    /// 本地标签。
    fn tags(&self, root: &Path) -> Result<Vec<TagInfo>, GitError>;
    /// stash 列表。
    fn stashes(&self, root: &Path) -> Result<Vec<StashEntry>, GitError>;
}

/// Git 写操作抽象；失败返回错误，成功后由调用方再 `refresh`。
pub trait GitWriter: Send + Sync {
    fn checkout(&self, root: &Path, name: &str) -> Result<(), GitError>;
    fn stash_push(&self, root: &Path, message: Option<&str>) -> Result<(), GitError>;
    fn stash_pop(&self, root: &Path, selector: &str) -> Result<(), GitError>;
    fn stash_drop(&self, root: &Path, selector: &str) -> Result<(), GitError>;
    fn stage(&self, root: &Path, paths: &[String]) -> Result<(), GitError>;
    fn unstage(&self, root: &Path, paths: &[String]) -> Result<(), GitError>;
    fn discard(&self, root: &Path, paths: &[String]) -> Result<(), GitError>;
    fn commit(&self, root: &Path, message: &str) -> Result<(), GitError>;
    fn switch_branch(&self, root: &Path, branch: &str) -> Result<(), GitError>;
    fn create_branch(&self, root: &Path, branch: &str) -> Result<(), GitError>;
}

/// 系统 `git` CLI 实现。
#[derive(Debug, Default, Clone, Copy)]
pub struct CliGitClient;

impl GitClient for CliGitClient {
    fn refresh(&self, start: &Path) -> Result<StatusSnapshot, GitError> {
        // rev-parse 在非仓库里返回 128；这里把它规整成 NotARepo 而不是命令错误。
        let toplevel = match run_git(&command::argv_repo_root(start), true) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).trim().to_string(),
            Err(GitError::CommandFailed { .. }) => return Err(GitError::NotARepo),
            Err(err) => return Err(err),
        };
        if toplevel.is_empty() {
            return Err(GitError::NotARepo);
        }
        let repo_root = PathBuf::from(toplevel);
        let bytes = run_git(&command::argv_status(&repo_root), true)?;
        let status = parse_status_v2(&bytes)?;
        Ok(StatusSnapshot { repo_root, status })
    }
}

fn run_git(argv: &[String], readonly: bool) -> Result<Vec<u8>, GitError> {
    git_binary(argv, readonly).map(|out| out.stdout)
}

/// 跑一条 git 命令并只关心退出码与 stderr（写操作用）。
fn git_binary(argv: &[String], readonly: bool) -> Result<std::process::Output, GitError> {
    let Some((program, rest)) = argv.split_first() else {
        return Err(GitError::ParseFailed {
            context: "空命令".into(),
        });
    };
    let mut command = Command::new(program);
    command.args(rest);
    if readonly {
        command.envs(command::env_readonly());
    } else {
        command.envs(command::env());
    }
    match command.output() {
        Ok(output) => {
            if output.status.success() {
                Ok(output)
            } else {
                Err(GitError::CommandFailed {
                    code: output.status.code(),
                    stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
                })
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Err(GitError::GitMissing),
        Err(err) => Err(GitError::CommandFailed {
            code: None,
            stderr: err.to_string(),
        }),
    }
}

impl GitBrowser for CliGitClient {
    fn numstat(&self, root: &Path, cached: bool) -> Result<Vec<NumStat>, GitError> {
        let bytes = run_git(&command::argv_numstat(root, cached), true)?;
        Ok(parse_numstat(&String::from_utf8_lossy(&bytes)))
    }

    fn diff(
        &self,
        root: &Path,
        paths: &[String],
        staged: bool,
        _ignore_whitespace: bool,
    ) -> Result<Vec<DiffFile>, GitError> {
        let argv = if staged {
            command::argv_diff_cached(root, paths, false)
        } else {
            command::argv_diff(root, paths, false)
        };
        let bytes = run_git(&argv, true)?;
        Ok(parse_unified_diff(&String::from_utf8_lossy(&bytes)))
    }

    fn show(&self, root: &Path, hash: &str) -> Result<Vec<DiffFile>, GitError> {
        let bytes = run_git(&command::argv_show(root, hash), true)?;
        Ok(parse_unified_diff(&String::from_utf8_lossy(&bytes)))
    }

    fn log(&self, root: &Path, count: usize) -> Result<Vec<LogEntry>, GitError> {
        let bytes = run_git(&command::argv_log(root, count), true)?;
        parse_log(&bytes)
    }

    fn branches(&self, root: &Path) -> Result<Vec<BranchInfo>, GitError> {
        let bytes = run_git(&command::argv_branches(root), true)?;
        Ok(parse_branches(&bytes))
    }

    fn show_text(&self, root: &Path, hash: &str) -> Result<String, GitError> {
        let bytes = run_git(&command::argv_show(root, hash), true)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn show_file_text(&self, root: &Path, hash: &str, path: &str) -> Result<String, GitError> {
        let bytes = run_git(&command::argv_show_file(root, hash, path), true)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn diff_text(
        &self,
        root: &Path,
        paths: &[String],
        staged: bool,
        ignore_whitespace: bool,
    ) -> Result<String, GitError> {
        let argv = if staged {
            command::argv_diff_cached(root, paths, ignore_whitespace)
        } else {
            command::argv_diff(root, paths, ignore_whitespace)
        };
        let bytes = run_git(&argv, true)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    fn tags(&self, root: &Path) -> Result<Vec<TagInfo>, GitError> {
        let bytes = run_git(&command::argv_tags(root), true)?;
        Ok(parse_tags(&bytes))
    }

    fn stashes(&self, root: &Path) -> Result<Vec<StashEntry>, GitError> {
        let bytes = run_git(&command::argv_stash_list(root), true)?;
        Ok(parse_stash_list(&bytes))
    }
}

impl GitWriter for CliGitClient {
    fn stage(&self, root: &Path, paths: &[String]) -> Result<(), GitError> {
        run_git(&command::argv_add(root, paths), false).map(|_| ())
    }

    fn unstage(&self, root: &Path, paths: &[String]) -> Result<(), GitError> {
        run_git(&command::argv_restore_staged(root, paths), false).map(|_| ())
    }

    fn discard(&self, root: &Path, paths: &[String]) -> Result<(), GitError> {
        run_git(&command::argv_restore_worktree(root, paths), false).map(|_| ())
    }

    fn commit(&self, root: &Path, message: &str) -> Result<(), GitError> {
        run_git(&command::argv_commit(root, message), false).map(|_| ())
    }

    fn switch_branch(&self, root: &Path, branch: &str) -> Result<(), GitError> {
        run_git(&command::argv_switch(root, branch), false).map(|_| ())
    }

    fn create_branch(&self, root: &Path, branch: &str) -> Result<(), GitError> {
        run_git(&command::argv_switch_c(root, branch), false).map(|_| ())
    }

    /// 检出任意 ref（分支 / 标签）。
    fn checkout(&self, root: &Path, name: &str) -> Result<(), GitError> {
        run_git(&command::argv_checkout(root, name), false).map(|_| ())
    }

    fn stash_push(&self, root: &Path, message: Option<&str>) -> Result<(), GitError> {
        run_git(&command::argv_stash_push(root, message), false).map(|_| ())
    }

    fn stash_pop(&self, root: &Path, selector: &str) -> Result<(), GitError> {
        run_git(&command::argv_stash_pop(root, selector), false).map(|_| ())
    }

    fn stash_drop(&self, root: &Path, selector: &str) -> Result<(), GitError> {
        run_git(&command::argv_stash_drop(root, selector), false).map(|_| ())
    }
}

/// 测试用固定结果客户端（`#[cfg(test)]`）。
#[cfg(test)]
pub struct FakeGitClient {
    pub snapshot: Option<StatusSnapshot>,
    pub error: Option<&'static str>,
}

#[cfg(test)]
impl GitClient for FakeGitClient {
    fn refresh(&self, _start: &Path) -> Result<StatusSnapshot, GitError> {
        match (&self.snapshot, self.error) {
            (Some(snapshot), _) => Ok(snapshot.clone()),
            (_, Some(error)) => Err(GitError::CommandFailed {
                code: Some(1),
                stderr: error.to_string(),
            }),
            _ => Err(GitError::NotARepo),
        }
    }
}

#[cfg(test)]
impl GitBrowser for FakeGitClient {
    fn numstat(&self, _root: &Path, _cached: bool) -> Result<Vec<NumStat>, GitError> {
        Ok(Vec::new())
    }
    fn diff(
        &self,
        _root: &Path,
        _paths: &[String],
        _staged: bool,
        _ignore_whitespace: bool,
    ) -> Result<Vec<DiffFile>, GitError> {
        Ok(Vec::new())
    }
    fn show(&self, _root: &Path, _hash: &str) -> Result<Vec<DiffFile>, GitError> {
        Ok(Vec::new())
    }
    fn log(&self, _root: &Path, _count: usize) -> Result<Vec<LogEntry>, GitError> {
        Ok(Vec::new())
    }
    fn branches(&self, _root: &Path) -> Result<Vec<BranchInfo>, GitError> {
        Ok(Vec::new())
    }
    fn show_text(&self, _root: &Path, _hash: &str) -> Result<String, GitError> {
        Ok(String::new())
    }
    fn show_file_text(&self, _root: &Path, _hash: &str, _path: &str) -> Result<String, GitError> {
        Ok(String::new())
    }
    fn diff_text(
        &self,
        _root: &Path,
        _paths: &[String],
        _staged: bool,
        _ignore_whitespace: bool,
    ) -> Result<String, GitError> {
        Ok(String::new())
    }

    fn tags(&self, _root: &Path) -> Result<Vec<TagInfo>, GitError> {
        Ok(Vec::new())
    }
    fn stashes(&self, _root: &Path) -> Result<Vec<StashEntry>, GitError> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
impl GitWriter for FakeGitClient {
    fn stage(&self, _root: &Path, _paths: &[String]) -> Result<(), GitError> {
        Ok(())
    }
    fn unstage(&self, _root: &Path, _paths: &[String]) -> Result<(), GitError> {
        Ok(())
    }
    fn discard(&self, _root: &Path, _paths: &[String]) -> Result<(), GitError> {
        Ok(())
    }
    fn commit(&self, _root: &Path, _message: &str) -> Result<(), GitError> {
        Ok(())
    }
    fn switch_branch(&self, _root: &Path, _branch: &str) -> Result<(), GitError> {
        Ok(())
    }
    fn create_branch(&self, _root: &Path, _branch: &str) -> Result<(), GitError> {
        Ok(())
    }
    fn checkout(&self, _root: &Path, _name: &str) -> Result<(), GitError> {
        Ok(())
    }
    fn stash_push(&self, _root: &Path, _message: Option<&str>) -> Result<(), GitError> {
        Ok(())
    }
    fn stash_pop(&self, _root: &Path, _selector: &str) -> Result<(), GitError> {
        Ok(())
    }
    fn stash_drop(&self, _root: &Path, _selector: &str) -> Result<(), GitError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn git_available() -> bool {
        Command::new("git")
            .arg("--version")
            .output()
            .map(|out| out.status.success())
            .unwrap_or(false)
    }

    /// 真实 git 端到端：临时仓库 → 未跟踪文件 → 状态快照。
    #[test]
    fn cli_client_reads_temp_repo_status() {
        if !git_available() {
            eprintln!("跳过：未安装 git");
            return;
        }
        let dir = std::env::temp_dir().join(format!("nn-git-client-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let init = Command::new("git")
            .args(["-C", dir.to_str().unwrap(), "init", "-q"])
            .output()
            .unwrap();
        assert!(init.status.success());
        fs::write(dir.join("a.txt"), "hello\n").unwrap();

        let snapshot = CliGitClient.refresh(&dir).unwrap();
        let expected = fs::canonicalize(&dir).unwrap();
        let actual = fs::canonicalize(&snapshot.repo_root).unwrap();
        assert_eq!(actual, expected);
        assert!(
            snapshot
                .status
                .entries
                .iter()
                .any(|e| e.path == Path::new("a.txt") && e.is_untracked()),
            "未跟踪文件应出现在状态里：{:?}",
            snapshot.status.entries
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn non_repo_maps_to_not_a_repo() {
        if !git_available() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("nn-git-norepo-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let err = CliGitClient.refresh(&dir).unwrap_err();
        assert!(matches!(err, GitError::NotARepo), "got {err:?}");
        let _ = fs::remove_dir_all(&dir);
    }
}
