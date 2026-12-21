//! Git 执行层：把 `nn-git` 构造的命令真正跑起来。
//!
//! - `GitClient` 抽象，便于 `#[gpui::test]` / 单测用 `FakeGitClient` 注入固定结果；
//! - `CliGitClient` 用系统 `git` 子进程（不经过 shell），环境见 `nn_git::command`。
//! - 所有调用都是同步阻塞的；调用方（git_panel）负责放到后台线程。

use std::path::{Path, PathBuf};
use std::process::Command;

use nn_git::{
    BranchInfo, DiffFile, GitError, LogEntry, MergeState, NumStat, RepoStatus, StashEntry, TagInfo,
    command, parse_branches, parse_log, parse_numstat, parse_stash_list, parse_status_v2,
    parse_tags, parse_unified_diff,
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
    /// 单文件历史（`--follow`，跨改名追溯）。
    fn log_follow(&self, root: &Path, path: &str, count: usize) -> Result<Vec<LogEntry>, GitError>;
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
    /// stash 的 patch 原文（只读预览）。
    fn stash_show_text(&self, root: &Path, selector: &str) -> Result<String, GitError>;
}

/// Git 写操作抽象；失败返回错误，成功后由调用方再 `refresh`。
pub trait GitWriter: Send + Sync {
    fn checkout(&self, root: &Path, name: &str) -> Result<(), GitError>;
    fn stash_push(
        &self,
        root: &Path,
        message: Option<&str>,
        include_untracked: bool,
    ) -> Result<(), GitError>;
    fn stash_apply(&self, root: &Path, selector: &str) -> Result<(), GitError>;
    fn stash_pop(&self, root: &Path, selector: &str) -> Result<(), GitError>;
    fn stash_drop(&self, root: &Path, selector: &str) -> Result<(), GitError>;
    fn stage(&self, root: &Path, paths: &[String]) -> Result<(), GitError>;
    fn unstage(&self, root: &Path, paths: &[String]) -> Result<(), GitError>;
    fn discard(&self, root: &Path, paths: &[String]) -> Result<(), GitError>;
    fn commit(&self, root: &Path, message: &str) -> Result<(), GitError>;
    fn amend_commit(&self, root: &Path, message: &str) -> Result<(), GitError>;
    /// 把相对路径写入仓库根的 `.gitignore`（已存在则不动）。
    fn add_to_gitignore(&self, root: &Path, paths: &[String]) -> Result<(), GitError>;
    fn switch_branch(&self, root: &Path, branch: &str) -> Result<(), GitError>;
    fn create_branch(&self, root: &Path, branch: &str) -> Result<(), GitError>;
    fn delete_branch(&self, root: &Path, branch: &str) -> Result<(), GitError>;
    fn rename_branch(&self, root: &Path, old: &str, new: &str) -> Result<(), GitError>;
    fn create_tag(&self, root: &Path, name: &str) -> Result<(), GitError>;
    /// 新建注释标签（`git tag -a <name> -m <message>`）。
    fn create_tag_annotated(&self, root: &Path, name: &str, message: &str) -> Result<(), GitError>;
    fn delete_tag(&self, root: &Path, name: &str) -> Result<(), GitError>;
    /// 获取远程更新（fetch）。
    fn fetch(&self, root: &Path) -> Result<(), GitError>;
    /// 拉取（仅快进）。
    fn pull(&self, root: &Path) -> Result<(), GitError>;
    /// 推送当前分支。
    fn push(&self, root: &Path) -> Result<(), GitError>;
    /// 发布分支并设置上游（`push -u origin <branch>`）。
    fn publish_branch(&self, root: &Path, branch: &str) -> Result<(), GitError>;
    /// 对索引应用/反向应用单个 hunk 的 patch（`git apply --cached`）。
    fn apply_patch_cached(&self, root: &Path, patch: &str, reverse: bool) -> Result<(), GitError>;
    /// 从某提交创建并切换到新分支。
    fn create_branch_at(&self, root: &Path, name: &str, hash: &str) -> Result<(), GitError>;
    /// 摘取提交（cherry-pick）。
    fn cherry_pick(&self, root: &Path, hash: &str) -> Result<(), GitError>;
    /// 还原提交（revert，创建反向提交）。
    fn revert(&self, root: &Path, hash: &str) -> Result<(), GitError>;
    /// 继续多步操作（merge / rebase / cherry-pick / revert --continue）。
    fn merge_state_continue(&self, root: &Path, state: MergeState) -> Result<(), GitError>;
    /// 放弃多步操作（…--abort）。
    fn merge_state_abort(&self, root: &Path, state: MergeState) -> Result<(), GitError>;
    /// 删除未跟踪文件 / 目录（仅传工作区相对路径；不含 `..` 越界）。
    fn delete_untracked(&self, root: &Path, paths: &[String]) -> Result<(), GitError>;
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
        let mut status = parse_status_v2(&bytes)?;
        // porcelain 只反映“有冲突的 merge”；无冲突的 rebase/cherry-pick/revert
        // 需看 `.git` 结构，故用探测结果补齐（冲突 merge 也以探测为准）。
        let detected = nn_git::detect_merge_state(&repo_root);
        if detected.is_active() {
            status.merge_state = detected;
        }
        Ok(StatusSnapshot { repo_root, status })
    }
}

fn run_git(argv: &[String], readonly: bool) -> Result<Vec<u8>, GitError> {
    git_binary(argv, readonly).map(|out| out.stdout)
}

/// 把 `input` 作为 stdin 跑一条 git 命令（`git apply` 用）。
fn run_git_stdin(argv: &[String], input: &[u8]) -> Result<Vec<u8>, GitError> {
    git_binary_input(argv, false, Some(input)).map(|out| out.stdout)
}

/// 跑一条 git 命令并只关心退出码与 stderr（写操作用），带超时与杀进程。
///
/// 子进程的 stdout / stderr 交给两个读取线程，主线程轮询 `try_wait`；
/// 超过 [`GIT_CALL_TIMEOUT`] 仍无退出即 `kill`，避免 pre-commit hook 死循环 /
/// index.lock 等待 / 慢盘把后台线程永久挂住（loading 永真、线程泄漏）。
fn git_binary(argv: &[String], readonly: bool) -> Result<std::process::Output, GitError> {
    git_binary_input(argv, readonly, None)
}

/// 跑一条 git 命令并把 `input` 写入其 stdin（如 `git apply`）。
fn git_binary_input(
    argv: &[String],
    readonly: bool,
    input: Option<&[u8]>,
) -> Result<std::process::Output, GitError> {
    use std::io::{Read, Write};
    use std::process::{Output, Stdio};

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
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    // 移除会劫持仓库/索引的继承环境变量（envs 只做追加，不能靠 env.remove）。
    for var in command::HIJACK_ENV_VARS {
        command.env_remove(var);
    }
    if input.is_some() {
        command.stdin(Stdio::piped());
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Err(GitError::GitMissing),
        Err(err) => {
            return Err(GitError::CommandFailed {
                code: None,
                stderr: err.to_string(),
            });
        }
    };

    // 并发排空管道，避免子进程写满管道缓冲区后死锁。
    let (tx_out, rx_out) = std::sync::mpsc::channel();
    let (tx_err, rx_err) = std::sync::mpsc::channel();
    if let Some(mut out) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = out.read_to_end(&mut buf);
            let _ = tx_out.send(buf);
        });
    }
    if let Some(mut err) = child.stderr.take() {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = err.read_to_end(&mut buf);
            let _ = tx_err.send(buf);
        });
    }

    // stdin 在独立线程写入：大 patch 可能写满管道，若在读取线程启动前同步写会
    // 与子进程的 stderr 输出互相阻塞（且不受下方超时约束）。
    if let Some(data) = input
        && let Some(mut stdin) = child.stdin.take()
    {
        let data = data.to_vec();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&data);
        });
    }

    let deadline = std::time::Instant::now() + GIT_CALL_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                // 进程退出后读取线程可能尚未排空管道，用带超时的 recv
                // （而非 try_recv）避免把输出误判为空。
                let wait = std::time::Duration::from_secs(2);
                let stdout = rx_out.recv_timeout(wait).unwrap_or_default();
                let stderr = rx_err.recv_timeout(wait).unwrap_or_default();
                return if status.success() {
                    Ok(Output {
                        status,
                        stdout,
                        stderr,
                    })
                } else {
                    Err(GitError::CommandFailed {
                        code: status.code(),
                        stderr: String::from_utf8_lossy(&stderr).into_owned(),
                    })
                };
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = rx_out.try_recv();
                    let _ = rx_err.try_recv();
                    return Err(GitError::CommandTimedOut);
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(err) => {
                return Err(GitError::CommandFailed {
                    code: None,
                    stderr: err.to_string(),
                });
            }
        }
    }
}

/// 单次 git 命令超时。常规 status 毫秒级，30s 足以覆盖慢 hook / 慢盘。
const GIT_CALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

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
    fn log_follow(&self, root: &Path, path: &str, count: usize) -> Result<Vec<LogEntry>, GitError> {
        let bytes = run_git(&command::argv_log_follow(root, path, count), true)?;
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

    fn stash_show_text(&self, root: &Path, selector: &str) -> Result<String, GitError> {
        let bytes = run_git(&command::argv_stash_show(root, selector), true)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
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

    fn amend_commit(&self, root: &Path, message: &str) -> Result<(), GitError> {
        run_git(&command::argv_commit_amend(root, message), false).map(|_| ())
    }

    fn add_to_gitignore(&self, root: &Path, paths: &[String]) -> Result<(), GitError> {
        let file = root.join(".gitignore");
        let mut content = std::fs::read_to_string(&file).unwrap_or_default();
        let mut changed = false;
        for path in paths {
            let entry = path.trim();
            if entry.is_empty() {
                continue;
            }
            if content.lines().any(|line| line.trim() == entry) {
                continue; // 已存在
            }
            if !content.is_empty() && !content.ends_with('\n') {
                content.push('\n');
            }
            content.push_str(entry);
            content.push('\n');
            changed = true;
        }
        if !changed {
            return Ok(());
        }
        std::fs::write(&file, content).map_err(|err| GitError::CommandFailed {
            code: None,
            stderr: err.to_string(),
        })
    }

    fn switch_branch(&self, root: &Path, branch: &str) -> Result<(), GitError> {
        run_git(&command::argv_switch(root, branch), false).map(|_| ())
    }

    fn create_branch(&self, root: &Path, branch: &str) -> Result<(), GitError> {
        run_git(&command::argv_switch_c(root, branch), false).map(|_| ())
    }

    fn delete_branch(&self, root: &Path, branch: &str) -> Result<(), GitError> {
        run_git(&command::argv_branch_delete(root, branch), false).map(|_| ())
    }

    fn rename_branch(&self, root: &Path, old: &str, new: &str) -> Result<(), GitError> {
        run_git(&command::argv_branch_rename(root, old, new), false).map(|_| ())
    }

    fn create_tag(&self, root: &Path, name: &str) -> Result<(), GitError> {
        run_git(&command::argv_tag_create(root, name), false).map(|_| ())
    }
    fn create_tag_annotated(&self, root: &Path, name: &str, message: &str) -> Result<(), GitError> {
        run_git(
            &command::argv_tag_create_annotated(root, name, message),
            false,
        )
        .map(|_| ())
    }

    fn delete_tag(&self, root: &Path, name: &str) -> Result<(), GitError> {
        run_git(&command::argv_tag_delete(root, name), false).map(|_| ())
    }

    fn fetch(&self, root: &Path) -> Result<(), GitError> {
        run_git(&command::argv_fetch(root), false).map(|_| ())
    }

    fn pull(&self, root: &Path) -> Result<(), GitError> {
        run_git(&command::argv_pull(root), false).map(|_| ())
    }

    fn push(&self, root: &Path) -> Result<(), GitError> {
        run_git(&command::argv_push(root), false).map(|_| ())
    }

    fn publish_branch(&self, root: &Path, branch: &str) -> Result<(), GitError> {
        run_git(&command::argv_push_upstream(root, branch), false).map(|_| ())
    }

    fn apply_patch_cached(&self, root: &Path, patch: &str, reverse: bool) -> Result<(), GitError> {
        run_git_stdin(&command::argv_apply_cached(root, reverse), patch.as_bytes()).map(|_| ())
    }

    fn create_branch_at(&self, root: &Path, name: &str, hash: &str) -> Result<(), GitError> {
        run_git(&command::argv_create_branch_at(root, name, hash), false).map(|_| ())
    }

    fn cherry_pick(&self, root: &Path, hash: &str) -> Result<(), GitError> {
        run_git(&command::argv_cherry_pick(root, hash), false).map(|_| ())
    }

    fn revert(&self, root: &Path, hash: &str) -> Result<(), GitError> {
        run_git(&command::argv_revert(root, hash), false).map(|_| ())
    }
    fn merge_state_continue(&self, root: &Path, state: MergeState) -> Result<(), GitError> {
        run_git(&command::argv_merge_state_continue(root, state), false).map(|_| ())
    }
    fn merge_state_abort(&self, root: &Path, state: MergeState) -> Result<(), GitError> {
        run_git(&command::argv_merge_state_abort(root, state), false).map(|_| ())
    }
    fn delete_untracked(&self, root: &Path, paths: &[String]) -> Result<(), GitError> {
        let io_err = |e: std::io::Error| GitError::CommandFailed {
            code: None,
            stderr: e.to_string(),
        };
        for path in paths {
            // 防越界：拒绝含 `..` 的路径段。
            if path.split(['/', '\\']).any(|seg| seg == "..") {
                continue;
            }
            let abs = root.join(path);
            match std::fs::symlink_metadata(&abs) {
                Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(&abs).map_err(io_err)?,
                Ok(_) => std::fs::remove_file(&abs).map_err(io_err)?,
                Err(_) => {} // 已不存在，忽略
            }
        }
        Ok(())
    }

    /// 检出任意 ref（分支 / 标签）。
    fn checkout(&self, root: &Path, name: &str) -> Result<(), GitError> {
        run_git(&command::argv_checkout(root, name), false).map(|_| ())
    }

    fn stash_push(
        &self,
        root: &Path,
        message: Option<&str>,
        include_untracked: bool,
    ) -> Result<(), GitError> {
        run_git(
            &command::argv_stash_push_full(root, message, include_untracked),
            false,
        )
        .map(|_| ())
    }

    fn stash_apply(&self, root: &Path, selector: &str) -> Result<(), GitError> {
        run_git(&command::argv_stash_apply(root, selector), false).map(|_| ())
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
    fn log_follow(
        &self,
        _root: &Path,
        _path: &str,
        _count: usize,
    ) -> Result<Vec<LogEntry>, GitError> {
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
    fn stash_show_text(&self, _root: &Path, _selector: &str) -> Result<String, GitError> {
        Ok(String::new())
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
    fn amend_commit(&self, _root: &Path, _message: &str) -> Result<(), GitError> {
        Ok(())
    }
    fn add_to_gitignore(&self, _root: &Path, _paths: &[String]) -> Result<(), GitError> {
        Ok(())
    }
    fn switch_branch(&self, _root: &Path, _branch: &str) -> Result<(), GitError> {
        Ok(())
    }
    fn create_branch(&self, _root: &Path, _branch: &str) -> Result<(), GitError> {
        Ok(())
    }
    fn delete_branch(&self, _root: &Path, _branch: &str) -> Result<(), GitError> {
        Ok(())
    }
    fn rename_branch(&self, _root: &Path, _old: &str, _new: &str) -> Result<(), GitError> {
        Ok(())
    }
    fn create_tag(&self, _root: &Path, _name: &str) -> Result<(), GitError> {
        Ok(())
    }
    fn create_tag_annotated(
        &self,
        _root: &Path,
        _name: &str,
        _message: &str,
    ) -> Result<(), GitError> {
        Ok(())
    }
    fn delete_tag(&self, _root: &Path, _name: &str) -> Result<(), GitError> {
        Ok(())
    }
    fn fetch(&self, _root: &Path) -> Result<(), GitError> {
        Ok(())
    }
    fn merge_state_continue(&self, _root: &Path, _state: MergeState) -> Result<(), GitError> {
        Ok(())
    }
    fn merge_state_abort(&self, _root: &Path, _state: MergeState) -> Result<(), GitError> {
        Ok(())
    }
    fn delete_untracked(&self, _root: &Path, _paths: &[String]) -> Result<(), GitError> {
        Ok(())
    }
    fn pull(&self, _root: &Path) -> Result<(), GitError> {
        Ok(())
    }
    fn push(&self, _root: &Path) -> Result<(), GitError> {
        Ok(())
    }
    fn publish_branch(&self, _root: &Path, _branch: &str) -> Result<(), GitError> {
        Ok(())
    }
    fn apply_patch_cached(
        &self,
        _root: &Path,
        _patch: &str,
        _reverse: bool,
    ) -> Result<(), GitError> {
        Ok(())
    }
    fn create_branch_at(&self, _root: &Path, _name: &str, _hash: &str) -> Result<(), GitError> {
        Ok(())
    }
    fn cherry_pick(&self, _root: &Path, _hash: &str) -> Result<(), GitError> {
        Ok(())
    }
    fn revert(&self, _root: &Path, _hash: &str) -> Result<(), GitError> {
        Ok(())
    }
    fn checkout(&self, _root: &Path, _name: &str) -> Result<(), GitError> {
        Ok(())
    }
    fn stash_push(
        &self,
        _root: &Path,
        _message: Option<&str>,
        _include_untracked: bool,
    ) -> Result<(), GitError> {
        Ok(())
    }
    fn stash_apply(&self, _root: &Path, _selector: &str) -> Result<(), GitError> {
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
    use nn_git::{hunk_patch, lines_patch};
    use std::fs;

    fn git_available() -> bool {
        Command::new("git")
            .arg("--version")
            .output()
            .map(|out| out.status.success())
            .unwrap_or(false)
    }

    /// 删除未跟踪文件 / 目录；含 `..` 的越界路径被忽略。
    #[test]
    fn delete_untracked_removes_files_and_dirs() {
        let base = std::env::temp_dir().join(format!("nn-del-untracked-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("sub")).unwrap();
        fs::write(base.join("a.txt"), "x").unwrap();
        fs::write(base.join("sub/b.txt"), "y").unwrap();

        CliGitClient
            .delete_untracked(&base, &["a.txt".to_string(), "sub".to_string()])
            .unwrap();
        assert!(!base.join("a.txt").exists());
        assert!(!base.join("sub").exists());

        // 越界路径被忽略，不 panic。
        CliGitClient
            .delete_untracked(&base, &["../evil".to_string()])
            .unwrap();

        let _ = fs::remove_dir_all(&base);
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

    /// 真实 git 端到端：本地仓库向 bare 远端 push 后，`fetch` 能取回分支。
    #[test]
    fn cli_client_fetches_from_bare_remote() {
        if !git_available() {
            eprintln!("跳过：未安装 git");
            return;
        }
        let dir = std::env::temp_dir().join(format!("nn-git-fetch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let src = dir.join("src");
        let bare = dir.join("remote.git");
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&bare).unwrap();
        for init in [
            Command::new("git")
                .args(["-C", bare.to_str().unwrap(), "init", "-q", "--bare"])
                .output()
                .unwrap(),
            Command::new("git")
                .args(["-C", src.to_str().unwrap(), "init", "-q"])
                .output()
                .unwrap(),
        ] {
            assert!(
                init.status.success(),
                "{:?}",
                String::from_utf8_lossy(&init.stderr)
            );
        }
        // 配置远端、提交并 push 到 bare 远端。
        let remote = Command::new("git")
            .args([
                "-C",
                src.to_str().unwrap(),
                "remote",
                "add",
                "origin",
                bare.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(remote.status.success());
        fs::write(src.join("a.txt"), "hello\n").unwrap();
        let add_file = Command::new("git")
            .args(["-C", src.to_str().unwrap(), "add", "-A", "--", "a.txt"])
            .output()
            .unwrap();
        assert!(
            add_file.status.success(),
            "{:?}",
            String::from_utf8_lossy(&add_file.stderr)
        );
        let commit = Command::new("git")
            .args([
                "-C",
                src.to_str().unwrap(),
                "-c",
                "user.email=t@t",
                "-c",
                "user.name=t",
                "commit",
                "-q",
                "-m",
                "init",
            ])
            .output()
            .unwrap();
        assert!(
            commit.status.success(),
            "{:?}",
            String::from_utf8_lossy(&commit.stderr)
        );
        let push = Command::new("git")
            .args([
                "-C",
                src.to_str().unwrap(),
                "push",
                "-q",
                "origin",
                "HEAD:refs/heads/main",
            ])
            .output()
            .unwrap();
        assert!(
            push.status.success(),
            "{:?}",
            String::from_utf8_lossy(&push.stderr)
        );

        CliGitClient.fetch(&src).expect("fetch 应成功");

        let head = Command::new("git")
            .args([
                "-C",
                src.to_str().unwrap(),
                "rev-parse",
                "--verify",
                "origin/main",
            ])
            .output()
            .unwrap();
        assert!(
            head.status.success(),
            "fetch 后应存在 origin/main：{:?}",
            String::from_utf8_lossy(&head.stderr)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    fn run_ok(args: &[&str]) {
        let out = Command::new("git").args(args).output().unwrap();
        assert!(
            out.status.success(),
            "git {:?} 失败: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// 真实端到端：另一仓库推进远端后，`pull --ff-only` 能快进本地工作区。
    #[test]
    fn cli_client_pulls_fast_forward() {
        if !git_available() {
            eprintln!("跳过：未安装 git");
            return;
        }
        let dir = std::env::temp_dir().join(format!("nn-git-pull-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let a = dir.join("a");
        let b = dir.join("b");
        let bare = dir.join("remote.git");
        for sub in [&bare, &a, &b] {
            fs::create_dir_all(sub).unwrap();
        }
        run_ok(&["-C", bare.to_str().unwrap(), "init", "-q", "--bare"]);
        run_ok(&["-C", a.to_str().unwrap(), "init", "-q"]);
        run_ok(&["-C", b.to_str().unwrap(), "init", "-q"]);
        run_ok(&[
            "-C",
            a.to_str().unwrap(),
            "remote",
            "add",
            "origin",
            bare.to_str().unwrap(),
        ]);
        fs::write(a.join("f1.txt"), "one\n").unwrap();
        run_ok(&["-C", a.to_str().unwrap(), "add", "-A"]);
        run_ok(&[
            "-C",
            a.to_str().unwrap(),
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "-m",
            "one",
        ]);
        run_ok(&[
            "-C",
            a.to_str().unwrap(),
            "push",
            "-q",
            "origin",
            "HEAD:refs/heads/main",
        ]);
        run_ok(&["-C", a.to_str().unwrap(), "fetch", "-q", "origin"]);
        run_ok(&[
            "-C",
            a.to_str().unwrap(),
            "branch",
            "--set-upstream-to=origin/main",
        ]);

        // 另一克隆推进远端。
        run_ok(&[
            "-C",
            b.to_str().unwrap(),
            "remote",
            "add",
            "origin",
            bare.to_str().unwrap(),
        ]);
        run_ok(&["-C", b.to_str().unwrap(), "fetch", "-q", "origin"]);
        run_ok(&[
            "-C",
            b.to_str().unwrap(),
            "checkout",
            "-q",
            "-b",
            "main",
            "origin/main",
        ]);
        fs::write(b.join("f2.txt"), "two\n").unwrap();
        run_ok(&["-C", b.to_str().unwrap(), "add", "-A"]);
        run_ok(&[
            "-C",
            b.to_str().unwrap(),
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "-m",
            "two",
        ]);
        run_ok(&["-C", b.to_str().unwrap(), "push", "-q", "origin", "main"]);

        CliGitClient.pull(&a).expect("pull 快进应成功");
        assert!(a.join("f2.txt").exists(), "pull 后工作区应出现 f2.txt");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 真实端到端：用单个 hunk 的 patch 通过 `git apply --cached` 暂存该块。
    #[test]
    fn cli_client_applies_single_hunk_patch() {
        if !git_available() {
            eprintln!("跳过：未安装 git");
            return;
        }
        let dir = std::env::temp_dir().join(format!("nn-git-hunk-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        run_ok(&["-C", dir.to_str().unwrap(), "init", "-q"]);
        fs::write(dir.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        run_ok(&["-C", dir.to_str().unwrap(), "add", "-A"]);
        run_ok(&[
            "-C",
            dir.to_str().unwrap(),
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "-m",
            "base",
        ]);
        // 修改中间行，形成单个 hunk。
        fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();

        let text = CliGitClient
            .diff_text(&dir, &[], false, false)
            .expect("读取未暂存 diff");
        let files = parse_unified_diff(&text);
        assert_eq!(files.len(), 1);
        let patch = hunk_patch(&files[0], &files[0].hunks[0]).expect("hunk patch");
        CliGitClient
            .apply_patch_cached(&dir, &patch, false)
            .expect("apply --cached 应成功");

        let staged = Command::new("git")
            .args([
                "-C",
                dir.to_str().unwrap(),
                "diff",
                "--cached",
                "--name-only",
            ])
            .output()
            .unwrap();
        let names = String::from_utf8_lossy(&staged.stdout);
        assert!(
            names.lines().any(|line| line.trim() == "a.txt"),
            "暂存区应包含 a.txt，实际：{names:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// 真实端到端：选中单个 hunk 内的连续行（含上下文），`git apply --cached` 暂存该行段。
    #[test]
    fn cli_client_stages_selected_line_range() {
        if !git_available() {
            eprintln!("跳过：未安装 git");
            return;
        }
        let dir = std::env::temp_dir().join(format!("nn-git-lines-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        run_ok(&["-C", dir.to_str().unwrap(), "init", "-q"]);
        fs::write(dir.join("a.txt"), "one\ntwo\nthree\nfour\n").unwrap();
        run_ok(&["-C", dir.to_str().unwrap(), "add", "-A"]);
        run_ok(&[
            "-C",
            dir.to_str().unwrap(),
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "-m",
            "base",
        ]);
        // 只改第二行：hunk 行为 ctx, del, ins, ctx（索引 0..3）。
        fs::write(dir.join("a.txt"), "one\nTWO\nthree\nfour\n").unwrap();

        let text = CliGitClient
            .diff_text(&dir, &[], false, false)
            .expect("读取未暂存 diff");
        let files = parse_unified_diff(&text);
        assert_eq!(files.len(), 1);
        let hunk = &files[0].hunks[0];
        assert!(hunk.lines.len() >= 3);
        // 选中第 1..=2 行（删除 + 新增），自动带上下文。
        let patch = lines_patch(&files[0], hunk, 1, 2).expect("行段 patch");
        CliGitClient
            .apply_patch_cached(&dir, &patch, false)
            .expect("apply --cached 应成功");

        let staged = Command::new("git")
            .args(["-C", dir.to_str().unwrap(), "diff", "--cached", "a.txt"])
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&staged.stdout);
        assert!(
            out.contains("-two") && out.contains("+TWO"),
            "行段应暂存二行的改动，实际：{out:?}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// 真实端到端：stash push（含消息）→ apply（保留记录）。
    #[test]
    fn cli_client_stash_apply_keeps_entry() {
        if !git_available() {
            eprintln!("跳过：未安装 git");
            return;
        }
        let dir = std::env::temp_dir().join(format!("nn-git-stash-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        run_ok(&["-C", dir.to_str().unwrap(), "init", "-q"]);
        // revert / stash 等命令由 CliGitClient 执行、不带 -c 身份，需在仓库内配置。
        // core.autocrlf=false 保证 Windows 上 checkout 不把 LF 改成 CRLF。
        run_ok(&["-C", dir.to_str().unwrap(), "config", "user.email", "t@t"]);
        run_ok(&["-C", dir.to_str().unwrap(), "config", "user.name", "t"]);
        run_ok(&[
            "-C",
            dir.to_str().unwrap(),
            "config",
            "core.autocrlf",
            "false",
        ]);
        fs::write(dir.join("a.txt"), "one\n").unwrap();
        run_ok(&["-C", dir.to_str().unwrap(), "add", "-A"]);
        run_ok(&[
            "-C",
            dir.to_str().unwrap(),
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "-m",
            "base",
        ]);
        fs::write(dir.join("a.txt"), "two\n").unwrap();

        CliGitClient
            .stash_push(&dir, Some("wip"), false)
            .expect("stash push");
        assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap(), "one\n");
        let stashes = CliGitClient.stashes(&dir).unwrap();
        assert_eq!(stashes.len(), 1);
        assert!(stashes[0].message.contains("wip"));

        CliGitClient
            .stash_apply(&dir, &stashes[0].selector)
            .expect("stash apply");
        assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap(), "two\n");
        assert_eq!(
            CliGitClient.stashes(&dir).unwrap().len(),
            1,
            "apply 应保留 stash 记录"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    /// 真实端到端：`revert` 创建反向提交；`create_branch_at` 从某提交建分支。
    #[test]
    fn cli_client_revert_and_branch_at() {
        if !git_available() {
            eprintln!("跳过：未安装 git");
            return;
        }
        let dir = std::env::temp_dir().join(format!("nn-git-rev-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        run_ok(&["-C", dir.to_str().unwrap(), "init", "-q"]);
        // revert 会创建提交，需要仓库级身份（CliGitClient 不传 -c）。
        run_ok(&["-C", dir.to_str().unwrap(), "config", "user.email", "t@t"]);
        run_ok(&["-C", dir.to_str().unwrap(), "config", "user.name", "t"]);
        run_ok(&[
            "-C",
            dir.to_str().unwrap(),
            "config",
            "core.autocrlf",
            "false",
        ]);
        for i in 0..3 {
            fs::write(dir.join(format!("f{i}.txt")), format!("v{i}\n")).unwrap();
        }
        run_ok(&["-C", dir.to_str().unwrap(), "add", "-A"]);
        run_ok(&[
            "-C",
            dir.to_str().unwrap(),
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "-m",
            "base",
        ]);
        let head = Command::new("git")
            .args(["-C", dir.to_str().unwrap(), "rev-parse", "HEAD"])
            .output()
            .unwrap();
        let head = String::from_utf8_lossy(&head.stdout).trim().to_string();

        CliGitClient.revert(&dir, &head).expect("revert 应成功");

        // 从该提交建分支。
        CliGitClient
            .create_branch_at(&dir, "feature", &head)
            .expect("create_branch_at 应成功");
        let branch = Command::new("git")
            .args([
                "-C",
                dir.to_str().unwrap(),
                "rev-parse",
                "--verify",
                "refs/heads/feature",
            ])
            .output()
            .unwrap();
        assert!(branch.status.success(), "feature 分支应存在且指向该提交");
        let _ = fs::remove_dir_all(&dir);
    }
}
