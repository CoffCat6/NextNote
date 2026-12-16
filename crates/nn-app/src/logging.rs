//! 日志系统：`tracing` 落盘到缓存目录，按天轮转、保留 7 天；`NN_LOG` 可调级别。
//!
//! 本地优先：只写本地文件、不上报。用户报障时可用帮助菜单「打开日志目录」定位。

use std::path::PathBuf;
use std::sync::OnceLock;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};

/// 非阻塞写盘的后台 guard；持有到进程退出（Drop 时 flush）。
static GUARD: OnceLock<WorkerGuard> = OnceLock::new();

/// panic 钩子是否已安装（幂等，避免重复 take_hook 造成自我递归）。
static PANIC_HOOK: OnceLock<()> = OnceLock::new();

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

/// 安装 panic 钩子：把 panic 的位置、载荷与回溯写入日志，随后仍调用默认钩子
/// （保留 stderr 输出）。用户报障时可从日志目录里的 `panic` 记录定位崩溃点。
///
/// 幂等：重复调用不会重复安装（避免二次 `take_hook` 把本钩子当成“默认”而自我递归）。
pub fn install_panic_hook() {
    if PANIC_HOOK.set(()).is_err() {
        return;
    }
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "<未知位置>".to_string());
        let payload = payload_to_string(info.payload());
        let backtrace = std::backtrace::Backtrace::force_capture();
        tracing::error!(target: "panic", "panic at {location}: {payload}\n{backtrace}");
        // 保留默认行为（打印到 stderr，尊重 RUST_BACKTRACE 等）。
        default_hook(info);
    }));
}

/// 从 panic 载荷里取出可读消息（`&str` / `String` / 其它）。
fn payload_to_string(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "<非字符串 panic 载荷>".to_string()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn log_dir_is_under_log() {
        assert!(super::log_dir().ends_with("log"));
    }

    #[test]
    fn payload_extraction_handles_str_string_and_other() {
        let s: &str = "boom";
        assert_eq!(super::payload_to_string(&s), "boom");
        let owned = String::from("boom2");
        assert_eq!(super::payload_to_string(&owned), "boom2");
        let num = 42i32;
        assert_eq!(super::payload_to_string(&num), "<非字符串 panic 载荷>");
    }
}
