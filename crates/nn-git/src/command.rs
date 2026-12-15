//! Git 子命令参数构造与进程环境（**不执行**，执行在 `nn-app` 的 GitClient）。
//!
//! 约定：全部路径用 `-C <root>`，不经过 shell；`--` 隔开路径与选项。

use std::collections::HashMap;
use std::path::Path;

use crate::model::MergeState;

/// 会劫持仓库 / 索引位置的变量；执行层必须对子进程 `env_remove` 它们，
/// 防止从设置了这些变量的 shell（CI、别名、容器）启动时读写作用到错误仓库。
pub const HIJACK_ENV_VARS: [&str; 4] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
];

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
///
/// merge 提交只显示对第一父的 diff（`--first-parent`），避免逐父展开造成
/// 提交详情文件列表 / 行数徽章按父数重复。
pub fn argv_show(root: &Path, hash: &str) -> Vec<String> {
    extend(
        common(root),
        [
            "show",
            "--first-parent",
            "--no-color",
            "--format=",
            "--unified=3",
            hash,
        ],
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
        [
            "show",
            "--first-parent",
            "--no-color",
            "--format=",
            "--unified=3",
            hash,
        ],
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

/// 单文件历史（`git log --follow -- <path>`，跨改名追溯）。
pub fn argv_log_follow(root: &Path, path: &str, count: usize) -> Vec<String> {
    let count = count.clamp(1, 500).to_string();
    extend(
        common(root),
        [
            "log",
            "-n",
            count.as_str(),
            "--no-color",
            "--follow",
            "--format=%H%x1f%h%x1f%an%x1f%ae%x1f%aI%x1f%s%x1f%D%x1e",
            "--numstat",
            "--",
            path,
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

/// 修补上次提交（`git commit --amend -m <msg>`）。
pub fn argv_commit_amend(root: &Path, message: &str) -> Vec<String> {
    extend(common(root), ["commit", "--amend", "-m", message])
}

/// 切换分支（优先 `switch`，执行层对老版本回退 `checkout`）。
pub fn argv_switch(root: &Path, branch: &str) -> Vec<String> {
    extend(common(root), ["switch", branch])
}

/// 保存当前工作区改动到 stash（可选消息、是否含未跟踪文件）。
pub fn argv_stash_push_full(
    root: &Path,
    message: Option<&str>,
    include_untracked: bool,
) -> Vec<String> {
    let mut argv = extend(common(root), ["stash", "push"]);
    if include_untracked {
        argv.push("-u".into());
    }
    if let Some(message) = message.filter(|m| !m.trim().is_empty()) {
        argv.push("-m".into());
        argv.push(message.to_string());
    }
    argv
}

/// 保存当前工作区改动到 stash（可选消息）。
pub fn argv_stash_push(root: &Path, message: Option<&str>) -> Vec<String> {
    argv_stash_push_full(root, message, false)
}

/// 应用 stash（保留 stash 记录）。
pub fn argv_stash_apply(root: &Path, selector: &str) -> Vec<String> {
    extend(common(root), ["stash", "apply", selector])
}

/// 查看 stash 的 patch（只读预览）。
pub fn argv_stash_show(root: &Path, selector: &str) -> Vec<String> {
    extend(
        common(root),
        ["stash", "show", "-p", "--no-color", selector],
    )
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

/// 删除本地分支（`git branch -d`，Refs 安全删除；未合并会由 git 报错）。
pub fn argv_branch_delete(root: &Path, name: &str) -> Vec<String> {
    extend(common(root), ["branch", "-d", name])
}

/// 重命名本地分支（`git branch -m <old> <new>`）。
pub fn argv_branch_rename(root: &Path, old: &str, new: &str) -> Vec<String> {
    extend(common(root), ["branch", "-m", old, new])
}

/// 对索引应用单个 hunk 的 patch（`git apply --cached`）。
/// `reverse` 用于从已暂存状态反向应用（取消暂存某块）。
pub fn argv_apply_cached(root: &Path, reverse: bool) -> Vec<String> {
    let mut argv = extend(
        common(root),
        ["apply", "--cached", "--recount", "--whitespace=nowarn"],
    );
    if reverse {
        argv.push("--reverse".into());
    }
    argv
}

/// 从某提交创建并切换到新分支（`git switch -c <name> <hash>`）。
pub fn argv_create_branch_at(root: &Path, name: &str, hash: &str) -> Vec<String> {
    extend(common(root), ["switch", "-c", name, hash])
}

/// 摘取提交（`git cherry-pick <hash>`）。
pub fn argv_cherry_pick(root: &Path, hash: &str) -> Vec<String> {
    extend(common(root), ["cherry-pick", hash])
}

/// 还原提交（`git revert <hash>`，创建反向提交）。
pub fn argv_revert(root: &Path, hash: &str) -> Vec<String> {
    extend(common(root), ["revert", hash])
}

/// 获取远程更新（`git fetch`）：只更新远程引用与 FETCH_HEAD，不动工作区。
pub fn argv_fetch(root: &Path) -> Vec<String> {
    extend(common(root), ["fetch"])
}

/// 拉取远程更新（`git pull --ff-only`：仅快进，避免意外 merge / 冲突）。
pub fn argv_pull(root: &Path) -> Vec<String> {
    extend(common(root), ["pull", "--ff-only"])
}

/// 推送当前分支（`git push`，按已配置的 upstream）。
pub fn argv_push(root: &Path) -> Vec<String> {
    extend(common(root), ["push"])
}

/// 发布分支并设置上游（`git push -u origin <branch>`）。
pub fn argv_push_upstream(root: &Path, branch: &str) -> Vec<String> {
    extend(common(root), ["push", "-u", "origin", branch])
}

/// 新建注释标签（`git tag -a <name> -m <message>`）。
pub fn argv_tag_create_annotated(root: &Path, name: &str, message: &str) -> Vec<String> {
    extend(common(root), ["tag", "-a", name, "-m", message])
}

/// 新建轻量标签（`git tag <name>`）。
pub fn argv_tag_create(root: &Path, name: &str) -> Vec<String> {
    extend(common(root), ["tag", name])
}

/// 删除本地标签（`git tag -d <name>`）。
pub fn argv_tag_delete(root: &Path, name: &str) -> Vec<String> {
    extend(common(root), ["tag", "-d", name])
}

/// 新建并切换分支。
pub fn argv_switch_c(root: &Path, branch: &str) -> Vec<String> {
    extend(common(root), ["switch", "-c", branch])
}

/// 多步操作继续：按 MergeState 选 `merge/rebase/cherry-pick/revert --continue`。
pub fn argv_merge_state_continue(root: &Path, state: MergeState) -> Vec<String> {
    extend(common(root), [merge_state_subcommand(state), "--continue"])
}

/// 多步操作放弃：`…--abort`。
pub fn argv_merge_state_abort(root: &Path, state: MergeState) -> Vec<String> {
    extend(common(root), [merge_state_subcommand(state), "--abort"])
}

fn merge_state_subcommand(state: MergeState) -> &'static str {
    match state {
        MergeState::Rebase => "rebase",
        MergeState::CherryPick => "cherry-pick",
        MergeState::Revert => "revert",
        _ => "merge",
    }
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
    fn annotated_tag_builder_has_a_and_m() {
        let argv = argv_tag_create_annotated(root(), "v1", "release");
        assert!(argv.iter().any(|a| a == "-a"));
        assert!(argv.iter().any(|a| a == "-m"));
        assert!(argv.iter().any(|a| a == "v1"));
        assert!(argv.iter().any(|a| a == "release"));
    }

    #[test]
    fn log_follow_builder_has_follow_and_path() {
        let argv = argv_log_follow(root(), "src/a.rs", 30);
        assert!(argv.iter().any(|a| a == "--follow"));
        assert!(argv.iter().any(|a| a == "--"));
        assert_eq!(argv.last().map(String::as_str), Some("src/a.rs"));
    }

    #[test]
    fn merge_state_continue_abort_builders() {
        let c = argv_merge_state_continue(root(), MergeState::Rebase);
        assert!(c.iter().any(|a| a == "rebase"));
        assert!(c.iter().any(|a| a == "--continue"));
        let a = argv_merge_state_abort(root(), MergeState::CherryPick);
        assert!(a.iter().any(|a| a == "cherry-pick"));
        assert!(a.iter().any(|a| a == "--abort"));
        let m = argv_merge_state_abort(root(), MergeState::Merge);
        assert!(m.iter().any(|a| a == "merge"));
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
        // merge 提交用 --first-parent 只显示对第一父的 diff，避免逐父重复。
        assert!(
            argv_show(root(), "abc123")
                .iter()
                .any(|a| a == "--first-parent")
        );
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
        let amend = argv_commit_amend(root(), "amended");
        assert!(amend.iter().any(|a| a == "--amend"));
        assert!(amend.windows(2).any(|w| w[0] == "-m" && w[1] == "amended"));
        assert!(argv_switch(root(), "dev").iter().any(|a| a == "dev"));
        assert!(argv_switch_c(root(), "feature").iter().any(|a| a == "-c"));
        assert!(argv_branch_delete(root(), "old").iter().any(|a| a == "-d"));
        let ren = argv_branch_rename(root(), "old", "new");
        assert!(ren.iter().any(|a| a == "-m"));
        assert!(ren.iter().any(|a| a == "new"));
        assert!(argv_tag_create(root(), "v1").iter().any(|a| a == "v1"));
        let td = argv_tag_delete(root(), "v1");
        assert!(td.iter().any(|a| a == "tag"));
        assert!(td.iter().any(|a| a == "-d"));
        assert!(argv_fetch(root()).iter().any(|a| a == "fetch"));
        let su = argv_stash_push_full(root(), Some("wip"), true);
        assert!(su.iter().any(|a| a == "-u"));
        assert!(su.iter().any(|a| a == "-m"));
        assert!(
            argv_stash_apply(root(), "stash@{0}")
                .iter()
                .any(|a| a == "apply")
        );
        assert!(
            argv_stash_show(root(), "stash@{0}")
                .iter()
                .any(|a| a == "-p")
        );
        let cbp = argv_cherry_pick(root(), "abc");
        assert!(cbp.iter().any(|a| a == "cherry-pick"));
        assert!(cbp.iter().any(|a| a == "abc"));
        let rev = argv_revert(root(), "abc");
        assert!(rev.iter().any(|a| a == "revert"));
        let bca = argv_create_branch_at(root(), "nb", "abc");
        assert!(bca.iter().any(|a| a == "-c"));
        assert!(bca.iter().any(|a| a == "nb"));
        assert!(bca.iter().any(|a| a == "abc"));
        assert!(argv_pull(root()).iter().any(|a| a == "pull"));
        assert!(argv_push(root()).iter().any(|a| a == "push"));
        let pubb = argv_push_upstream(root(), "feature");
        assert!(pubb.iter().any(|a| a == "-u"));
        assert!(pubb.iter().any(|a| a == "origin"));
        assert!(pubb.iter().any(|a| a == "feature"));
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
