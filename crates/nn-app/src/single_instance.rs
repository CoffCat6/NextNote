//! 单实例（跨平台适配方案 D9，Batch 5）。
//!
//! 缓存目录下的锁文件 + OS 级写锁（flock / LockFileEx，随进程退出自动
//! 释放，无崩溃残留问题）。已有实例时返回 false，由 main 弹提示窗。

use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use fd_lock::RwLock;

static ACQUIRED: OnceLock<()> = OnceLock::new();

/// 尝试成为唯一实例；成功返回 true，已有实例返回 false。
/// 仅 main 启动时调用一次。
pub fn acquire() -> bool {
    if ACQUIRED.get().is_some() {
        return true;
    }
    let lock_path = nextnote::storage::cache_dir().join("nextnote.lock");
    // 缓存目录不可用：不阻塞启动（多实例风险自担，正常环境不会发生）
    if fs::create_dir_all(lock_path.parent().unwrap_or(Path::new("."))).is_err() {
        return true;
    }
    let Ok(file) = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
    else {
        return true;
    };
    let mut lock = RwLock::new(file);
    match lock.try_write() {
        // forget 掉 guard：锁保持到进程退出（guard 的 Drop 会解锁，故不运行它）
        Ok(guard) => {
            std::mem::forget(guard);
            let _ = ACQUIRED.set(());
            true
        }
        Err(_) => false,
    }
}
