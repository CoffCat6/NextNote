//! NextNote 应用层库：设置与文件持久化基础设施。
//!
//! nn-app 是 lib + bin 双目标：
//!
//! * 本库承载可单测、可复用的持久化层——[`storage`]（原子写盘 / 崩溃恢复
//!   快照 / 最近文件 / 搜索历史 / 会话）与 [`settings`]（设置读写与版本迁移）
//! * `main.rs`（bin 目标）暂未接入，仍用自己的 `mod watcher;` /
//!   `mod single_instance;` 声明；后续接线时改为 `use nextnote::...`
//!
//! 分层原则（继承 nextmd）：UI 不落盘，文件 IO 与设置读写全部在本层完成。

pub mod settings;
pub mod storage;
pub mod tabs;

pub use tabs::{OpenOutcome, TabEntry, TabSet};
