//! Git 子命令参数构造与进程环境（**不执行**，执行在 `nn-app` 的 GitClient）。
//!
//! 约定：全部路径用 `-C <root>`，不经过 shell；`--` 隔开路径与选项。

use std::collections::HashMap;
use std::path::Path;

/// 进程环境变量：所有读取与写入命令统一设置，避免交互提示与分页。
pub fn env() -> HashMap<String, String> {
    let mut env = HashMap::new();
    env.insert("GIT_TERMINAL_PROMPT".into(), "0".into());
    env.insert("GIT_ASKPASS".into(), "echo".into());
    env.insert("GIT_PAGER".into(), "cat".into());
    env.insert("PAGER".into(), "cat".into());
    env.insert("LC_ALL".into(), "C".into());
    env
}

/// 只读命令再加 `GIT_OPTIONAL_LOCKS=0`，跳过 `git status` 等命令可能做的可选锁。
pub fn env_readonly() -> HashMap<String, String> {
    let mut env = env();
    env.insert("GIT_OPTIONAL_LOCKS".into(), "0".into());
    env
}

/// 探测仓库根：`rev-parse --show-toplevel`。
pub fn argv_repo_root(root: &Path) -> Vec<String> {
    extend(common(root), ["rev-parse", "--show-toplevel"])
}

/// 状态快照（含 branch 头与未跟踪）。
pub fn argv_status(root: &Path) -> Vec<String> {
    extend(
        common(root),
        [
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--untracked-files=normal",
        ],
    )
}

/// 未暂存的工作区差异（可多路径）。
pub fn argv_diff(root: &Path, paths: &[String], ignore_whitespace: bool) -> Vec<String> {
    let mut argv = extend(
        common(root),
        ["diff", "--no-color", "--no-ext-diff", "--unified=3"],
    );
    if ignore_whitespace {
        argv.push("--ignore-all-space".into());
    }
    argv.push("--".into());
    argv.extend(paths.iter().cloned());
    argv
}

/// 已暂存（index）的差异。
pub fn argv_diff_cached(root: &Path, paths: &[String], ignore_whitespace: bool) -> Vec<String> {
    let mut argv = extend(
        common(root),
        [
            "diff",
            "--cached",
            "--no-color",
            "--no-ext-diff",
            "--unified=3",
        ],
    );
    if ignore_whitespace {
        argv.push("--ignore-all-space".into());
    }
    argv.push("--".into());
    argv.extend(paths.iter().cloned());
    argv
}

/// 每个文件的新增 / 删除行数（`cached` = 已暂存）。
pub fn argv_numstat(root: &Path, cached: bool) -> Vec<String> {
    let mut extra = vec!["diff", "--numstat", "--no-color"];
    if cached {
        extra.push("--cached");
    }
    expand(common(root), extra)
}

/// 某个提交的 unified diff（`git show`）。
pub fn argv_show(root: &Path, hash: &str) -> Vec<String> {
    extend(
        common(root),
        ["show", "-m", "--no-color", "--format=", "--unified=3", hash],
    )
}

/// 本地标签列表。
pub fn argv_tags(root: &Path) -> Vec<String> {
    extend(
        common(root),
        [
            "for-each-ref",
            "--format=%(refname:short)%x1f%(objecttype)%x1e",
            "refs/tags",
        ],
    )
}

/// 某个提交内单个文件的 unified diff。
pub fn argv_show_file(root: &Path, hash: &str, path: &str) -> Vec<String> {
    let mut argv = extend(
        common(root),
        ["show", "-m", "--no-color", "--format=", "--unified=3", hash],
    );
    argv.push("--".into());
    argv.push(path.to_string());
    argv
}

/// 最近提交历史（默认 50 条）。
pub fn argv_log(root: &Path, count: usize) -> Vec<String> {
    let count = count.clamp(1, 500).to_string();
    extend(
        common(root),
        [
            "log",
            "-n",
            count.as_str(),
            "--no-color",
            "--format=%H%x1f%h%x1f%an%x1f%ae%x1f%aI%x1f%s%x1f%D%x1e",
            "--numstat",
        ],
    )
}

/// 分支列表。
pub fn argv_branches(root: &Path) -> Vec<String> {
    extend(
        common(root),
        [
            "for-each-ref",
            "--format=%(refname:short)%x1f%(HEAD)%x1f%(upstream:short)%x1f%(upstream:trackshort)%x1e",
            "refs/heads",
        ],
    )
}

/// 暂存文件（`git add -A -- <paths>`）。
pub fn argv_add(root: &Path, paths: &[String]) -> Vec<String> {
    let mut argv = extend(common(root), ["add", "-A"]);
    argv.push("--".into());
    argv.extend(paths.iter().cloned());
    argv
}

/// 取消暂存（优先 `restore --staged`，老版本回退见执行层）。
pub fn argv_restore_staged(root: &Path, paths: &[String]) -> Vec<String> {
    let mut argv = extend(common(root), ["restore", "--staged"]);
    argv.push("--".into());
    argv.extend(paths.iter().cloned());
    argv
}

/// 丢弃工作区改动。
pub fn argv_restore_worktree(root: &Path, paths: &[String]) -> Vec<String> {
    let mut argv = extend(common(root), ["restore", "--worktree"]);
    argv.push("--".into());
    argv.extend(paths.iter().cloned());
    argv
}

/// 提交（整段消息作为单个 argv 参数）。
pub fn argv_commit(root: &Path, message: &str) -> Vec<String> {
    extend(common(root), ["commit", "-m", message])
}

/// 切换分支（优先 `switch`，执行层对老版本回退 `checkout`）。
pub fn argv_switch(root: &Path, branch: &str) -> Vec<String> {
    extend(common(root), ["switch", branch])
}

/// 保存当前工作区改动到 stash（可选消息）。
pub fn argv_stash_push(root: &Path, message: Option<&str>) -> Vec<String> {
    let mut argv = extend(common(root), ["stash", "push"]);
    if let Some(message) = message.filter(|m| !m.trim().is_empty()) {
        argv.push("-m".into());
        argv.push(message.to_string());
    }
    argv
}

/// 列出 stash。
pub fn argv_stash_list(root: &Path) -> Vec<String> {
    extend(
        common(root),
        ["stash", "list", "--format=%gd%x1f%gs%x1f%cr%x1e"],
    )
}

/// 恢复并删除一条 stash。
pub fn argv_stash_pop(root: &Path, selector: &str) -> Vec<String> {
    extend(common(root), ["stash", "pop", selector])
}

/// 删除一条 stash。
pub fn argv_stash_drop(root: &Path, selector: &str) -> Vec<String> {
    extend(common(root), ["stash", "drop", selector])
}

/// 检出分支 / 标签（`checkout` 对两者都适用）。
pub fn argv_checkout(root: &Path, name: &str) -> Vec<String> {
    extend(common(root), ["checkout", name])
}

/// 新建并切换分支。
pub fn argv_switch_c(root: &Path, branch: &str) -> Vec<String> {
    extend(common(root), ["switch", "-c", branch])
}

/// 公共 argv 前缀：`git` + `-C <root>` + 关闭路径转义。
fn common(root: &Path) -> Vec<String> {
    vec![
        "git".to_string(),
        "-C".to_string(),
        root.display().to_string(),
        "-c".to_string(),
        "core.quotepath=false".to_string(),
    ]
}

fn extend<const N: usize>(mut argv: Vec<String>, extra: [&str; N]) -> Vec<String> {
    argv.extend(extra.iter().map(|s| s.to_string()));
    argv
}

fn expand(mut argv: Vec<String>, extra: Vec<&str>) -> Vec<String> {
    argv.extend(extra.into_iter().map(|s| s.to_string()));
    argv
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> &'static Path {
        Path::new("/tmp/example-repo")
    }

    #[test]
    fn builders_contain_required_flags_and_paths() {
        assert!(argv_repo_root(root()).iter().any(|a| a == "rev-parse"));
        assert!(
            argv_status(root())
                .windows(2)
                .any(|w| w[0] == "-C" && w[1] == "/tmp/example-repo")
        );
        assert!(argv_status(root()).iter().any(|a| a == "--porcelain=v2"));
        assert!(argv_status(root()).iter().any(|a| a == "-z"));

        let diff = argv_diff(root(), &["src/a.rs".to_string()], false);
        assert!(diff.iter().any(|a| a == "--"));
        assert_eq!(diff.last().map(String::as_str), Some("src/a.rs"));

        let cached = argv_diff_cached(root(), &["README.md".to_string()], false);
        assert!(cached.iter().any(|a| a == "--cached"));

        assert!(argv_log(root(), 50).iter().any(|a| a == "-n"));
        // merge 提交需要 -m 展开为逐父标准 diff（否则解析器只认 diff --git 会丢弃）。
        assert!(argv_show(root(), "abc123").iter().any(|a| a == "-m"));
        assert!(argv_branches(root()).iter().any(|a| a == "for-each-ref"));

        let add = argv_add(root(), &["x.txt".to_string()]);
        assert!(add.iter().any(|a| a == "add"));
        assert!(add.iter().any(|a| a == "-A"));
        assert!(
            argv_restore_staged(root(), &["x.txt".to_string()])
                .iter()
                .any(|a| a == "--staged")
        );
        assert!(
            argv_restore_worktree(root(), &["x.txt".to_string()])
                .iter()
                .any(|a| a == "--worktree")
        );

        assert!(
            argv_commit(root(), "first\nmessage")
                .windows(2)
                .any(|w| w[0] == "-m" && w[1] == "first\nmessage")
        );
        assert!(argv_switch(root(), "dev").iter().any(|a| a == "dev"));
        assert!(argv_switch_c(root(), "feature").iter().any(|a| a == "-c"));
    }

    #[test]
    fn env_disables_prompt_and_pager() {
        let env = env();
        assert_eq!(
            env.get("GIT_TERMINAL_PROMPT").map(String::as_str),
            Some("0")
        );
        assert_eq!(env.get("GIT_PAGER").map(String::as_str), Some("cat"));
        assert_eq!(env.get("LC_ALL").map(String::as_str), Some("C"));
        let ro = env_readonly();
        assert_eq!(ro.get("GIT_OPTIONAL_LOCKS").map(String::as_str), Some("0"));
    }
}
