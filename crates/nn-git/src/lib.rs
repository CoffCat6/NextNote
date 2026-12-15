//! NextNote Git 领域纯逻辑层：模型、porcelain v2 / diff / log 输出解析、命令构造。
//!
//! 零 GPUI、零 IO：所有执行由 `nn-app` 的 `GitClient` 负责，本 crate 只提供
//! 可 headless 单元测试的纯函数。

pub mod branch;
pub mod command;
pub mod diff;
pub mod error;
pub mod log;
pub mod model;
pub mod numstat;
pub mod stash;
pub mod status;

pub use branch::{BranchInfo, TagInfo, parse_branches, parse_tags};
pub use diff::{changed_lines_map, hunk_patch, lines_patch, parse_unified_diff};
pub use error::GitError;
pub use log::parse_log;
pub use model::{
    BranchStatus, DiffFile, DiffHunk, DiffLine, DiffTag, FileEntry, LogEntry, MergeState,
    RepoStatus, StatusKind,
};
pub use numstat::{NumStat, parse_numstat};
pub use stash::{StashEntry, parse_stash_list};
pub use status::{detect_merge_state, parse_status_v2};
