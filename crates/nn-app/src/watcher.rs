// M0：监视器消费方（外部修改检测）随 M1 file_ops 集成，暂允许未使用
#![allow(dead_code)]

//! 文件监听信号（跨平台适配方案 D8，Batch 5）。
//!
//! notify 推荐后端（inotify / FSEvents / ReadDirectoryChangesW）把变更事件
//! 折叠为单调递增的"事件代次"，供文件编排层的快速通道任务轮询消费；
//! 创建失败（如网络盘、权限受限）时返回 None，上层退回 1.5s 轮询兜底。
//!
//! 防误报：本应用自己的写盘（autosave / 显式保存）也会触发事件，调用方
//! 在写盘成功后调 [`note_self_write`] 抬升"自写代次"，快速通道据此跳过
//! 一次事件，避免把自家保存误判为"外部修改"。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};

struct Signals {
    watcher: Mutex<RecommendedWatcher>,
    watched: Mutex<HashSet<PathBuf>>,
    event_epoch: AtomicU64,
    self_epoch: AtomicU64,
}

static SIGNALS: OnceLock<Signals> = OnceLock::new();

/// 启动全局监听信号源；仅 main 启动时调用一次，失败静默（轮询兜底）。
pub fn init() {
    if SIGNALS.get().is_some() {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let Ok(watcher) =
        notify::recommended_watcher(move |res: Result<notify::Event, notify::Error>| {
            if res.is_ok() {
                let _ = tx.send(());
            }
        })
    else {
        return;
    };
    let event_epoch = Arc::new(AtomicU64::new(0));
    let epoch_clone = event_epoch.clone();
    // 事件消费线程：批量排空积压事件后只 bump 一次（防抖合并）
    std::thread::spawn(move || {
        while rx.recv().is_ok() {
            while rx.try_recv().is_ok() {}
            epoch_clone.fetch_add(1, Ordering::Relaxed);
        }
    });
    let signals = Signals {
        watcher: Mutex::new(watcher),
        watched: Mutex::new(HashSet::new()),
        event_epoch: AtomicU64::new(0),
        self_epoch: AtomicU64::new(0),
    };
    let _ = SIGNALS.set(signals);
}

/// 本应用完成一次目标文件写盘后调用：快速通道据此跳过自家保存事件。
pub fn note_self_write() {
    if let Some(signals) = SIGNALS.get() {
        signals.self_epoch.fetch_add(1, Ordering::Relaxed);
    }
}

/// 供快速通道任务读取的当前代次快照。
pub fn epochs() -> (u64, u64) {
    match SIGNALS.get() {
        Some(signals) => (
            signals.event_epoch.load(Ordering::Relaxed),
            signals.self_epoch.load(Ordering::Relaxed),
        ),
        None => (0, 0),
    }
}

/// 监听是否已就绪（未就绪时上层只跑轮询）。
pub fn is_active() -> bool {
    SIGNALS.get().is_some()
}

/// 活动文档路径变化时重新校准监听（供轮询循环调用）：
/// 移除不再关注的旧路径（切换工作区/文档后残留），再补上新的关注路径。
pub fn retarget(active_path: Option<&Path>, ws_dir: Option<&Path>) {
    let mut desired: Vec<PathBuf> = Vec::new();
    if let Some(p) = active_path {
        desired.push(p.to_path_buf());
    }
    if let Some(d) = ws_dir {
        desired.push(d.to_path_buf());
    }
    let Some(signals) = SIGNALS.get() else {
        return;
    };
    let Ok(mut watcher) = signals.watcher.lock() else {
        return;
    };
    let Ok(mut watched) = signals.watched.lock() else {
        return;
    };
    // 先移除失效路径：否则旧工作区目录被递归监听（OS 句柄泄漏 + 失效事件
    // 持续抬升 event_epoch 触发无用扫描）
    let stale: Vec<PathBuf> = watched
        .iter()
        .filter(|p| !desired.contains(p))
        .cloned()
        .collect();
    for path in stale {
        let _ = watcher.unwatch(&path);
        watched.remove(&path);
    }
    for path in desired {
        if path.as_os_str().is_empty() || !watched.insert(path.clone()) {
            continue;
        }
        let recursive = path.is_dir();
        let mode = if recursive {
            RecursiveMode::Recursive
        } else {
            RecursiveMode::NonRecursive
        };
        // 已在监听 / 权限不足等错误一律忽略（轮询兜底仍在）
        let _ = watcher.watch(&path, mode);
    }
}
