//! Git 输出解析错误，统一由 `nn-git` 抛出，执行层按错误类型提示用户。

use std::fmt;

/// 通用 Git 解析错误（不可恢复）。
#[derive(Debug)]
pub enum GitError {
    /// 不是 Git 仓库（例如 `rev-parse --show-toplevel` 返回非 0）。
    NotARepo,
    /// 未检测到 git 可执行文件（系统未安装 / 不在 PATH）。
    GitMissing,
    /// 命令失败：携带退出码与 stderr 首行（Git 的报错就一句话，可展示）。
    CommandFailed { code: Option<i32>, stderr: String },
    /// 命令超时（默认 30s）：可能是 pre-commit hook 死循环或 index.lock 等待。
    CommandTimedOut,
    /// 输出格式无法按预期解析。
    ParseFailed { context: String },
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GitError::NotARepo => write!(f, "所选目录不在 Git 仓库内"),
            GitError::GitMissing => write!(f, "未检测到 git，请先安装 Git"),
            GitError::CommandFailed { code, stderr } => {
                let detail = stderr.lines().next().unwrap_or_default();
                if let Some(code) = code {
                    write!(f, "git 命令失败（{code}）：{detail}")
                } else {
                    write!(f, "git 命令失败：{detail}")
                }
            }
            GitError::CommandTimedOut => {
                write!(
                    f,
                    "git 命令超时（30s）已终止：可能是 pre-commit hook 死循环或 index.lock 等待"
                )
            }
            GitError::ParseFailed { context } => write!(f, "无法解析 git 输出（{context})"),
        }
    }
}

impl std::error::Error for GitError {}
