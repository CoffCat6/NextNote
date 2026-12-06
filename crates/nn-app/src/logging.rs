//! 日志系统：`tracing` 落盘到缓存目录，按天轮转、保留 7 天；`NN_LOG` 可调级别。
//!
//! 本地优先：只写本地文件、不上报。用户报障时可用帮助菜单「打开日志目录」定位。

use std::path::PathBuf;
use std::sync::OnceLock;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};

/// 非阻塞写盘的后台 guard；持有到进程退出（Drop 时 flush）。
static GUARD: OnceLock<WorkerGuard> = OnceLock::new();

/// 日志目录：`<cache>/log`。
pub fn log_dir() -> PathBuf {
    nextnote::storage::cache_dir().join("log")
}

/// 初始化全局订阅者。失败静默（不影响主流程）。
pub fn init() {
    if GUARD.get().is_some() {
        return;
    }
    let dir = log_dir();
    let _ = std::fs::create_dir_all(&dir);
    let appender = match tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("nextnote")
        .filename_suffix("log")
        .max_log_files(7)
        .build(&dir)
    {
        Ok(appender) => appender,
        Err(_) => return,
    };
    let (non_blocking, guard) = tracing_appender::non_blocking(appender);
    let filter = EnvFilter::try_from_env("NN_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(
            fmt::layer()
                .with_writer(non_blocking)
                .with_ansi(false)
                .with_target(true),
        )
        .try_init();
    let _ = GUARD.set(guard);
}

/// 在文件管理器中打开日志目录（帮助菜单用）。
pub fn reveal() {
    let dir = log_dir();
    let _ = std::fs::create_dir_all(&dir);
    let _ = nn_platform::reveal_in_file_manager(&dir);
}

#[cfg(test)]
mod tests {
    #[test]
    fn log_dir_is_under_log() {
        assert!(super::log_dir().ends_with("log"));
    }
}
