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
use std::path::PathBuf;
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

/// 文件（非递归） + 文件树已展开目录（非递归）的监听集合。
///
/// 只监听展开目录，避免对整棵工作区（含 target / node_modules）做递归监听；
/// 侧栏展开新目录后，下一次扫描会自动补上。
pub fn retarget_watches(files: &[PathBuf], dirs: &[PathBuf]) {
    retarget(planned_watches(files, dirs));
}

/// 计算本次应监听的目标集合：跳过空路径，files 与 dirs 之间去重（先到先得）。
///
/// 抽成纯函数便于 headless 测试（真正的 `watcher` 操作在 [`retarget`] 里）。
fn planned_watches(files: &[PathBuf], dirs: &[PathBuf]) -> Vec<(PathBuf, RecursiveMode)> {
    let mut desired: Vec<(PathBuf, RecursiveMode)> = Vec::new();
    for path in files.iter().chain(dirs) {
        if path.as_os_str().is_empty() || desired.iter().any(|(p, _)| p == path) {
            continue;
        }
        desired.push((path.clone(), RecursiveMode::NonRecursive));
    }
    desired
}

fn retarget(desired: Vec<(PathBuf, RecursiveMode)>) {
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
        .filter(|p| !desired.iter().any(|(path, _)| path == *p))
        .cloned()
        .collect();
    for path in stale {
        let _ = watcher.unwatch(&path);
        watched.remove(&path);
    }
    for (path, mode) in desired {
        if !watched.insert(path.clone()) {
            continue;
        }
        // 已在监听 / 权限不足等错误一律忽略（轮询兜底仍在）
        let _ = watcher.watch(&path, mode);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planned_watches_dedups_and_skips_empty() {
        let files = vec![
            PathBuf::from("/a.rs"),
            PathBuf::from(""),
            PathBuf::from("/b.rs"),
        ];
        let dirs = vec![
            PathBuf::from("/b.rs"), // 与 files 重复 → 去重
            PathBuf::from("/dir"),
            PathBuf::from("/dir"), // 自重复 → 去重
        ];
        let planned = planned_watches(&files, &dirs);
        let paths: Vec<PathBuf> = planned.into_iter().map(|(p, _)| p).collect();
        assert_eq!(
            paths,
            vec![
                PathBuf::from("/a.rs"),
                PathBuf::from("/b.rs"),
                PathBuf::from("/dir"),
            ]
        );
    }

    #[test]
    fn planned_watches_empty_inputs() {
        assert!(planned_watches(&[], &[]).is_empty());
    }
}
