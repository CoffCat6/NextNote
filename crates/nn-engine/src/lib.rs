//! NextNote 编辑引擎层。
//!
//! 职责：光标移动、编辑命令、撤销栈与查找替换。纯逻辑实现，
//! 不依赖 UI 框架，命令行为在 headless 环境下逐一验收。
//!
//! 坐标约定（继承 nextmd，计划书难点 3）：光标 = 全文 Rope 上的全局
//! 字节偏移（字符边界），行结构由 nn-core 的 `TextDocument` 派生。
//!
//! * [`cursor`]：←/→ 字素移动（跨行自然回绕）、↑/↓ 行级移动 +
//!   期望列、Home/End 行首尾、UAX-29 词界移动
//! * [`commands`]：插入/删除/粘贴、Enter + 自动缩进、缩进/反缩进、
//!   智能配对（参数化）、行移动/复制与通用包裹原语
//! * [`history`]：事务 + 撤销栈（同类型 800ms 成组，计划书难点 4）
//! * [`search`]：查找替换（大小写/全词/正则/保留大小写/选区作用域）

pub mod bookmarks;
pub mod bracket_match;
pub mod commands;
pub mod completion;
pub mod conflict;
pub mod cursor;
pub mod history;
pub mod search;
pub mod selection;
pub mod snippets;
pub mod sticky;

pub use bookmarks::Bookmarks;
pub use bracket_match::{bracket_highlight_range, indent_level, matching_bracket};
pub use completion::complete as complete_words;

pub use history::{CommandKind, History, RopeEdit};
pub use search::{
    SearchOptions, find_all, find_all_with_options, find_all_with_search, find_next,
    find_next_with_options, find_next_with_search, find_prev, find_prev_with_options,
    find_prev_with_search, is_valid_regex, replace_all, replace_all_with_options,
    replace_all_with_search, replace_current, replace_current_with_options,
    replace_current_with_search,
};
pub use selection::Selection;
pub use sticky::sticky_lines;
