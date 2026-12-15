//! 单实例（跨平台适配方案 D9，Batch 5）。
//!
//! 缓存目录下的锁文件 + OS 级写锁（flock / LockFileEx，随进程退出自动
//! 释放，无崩溃残留问题）。已有实例时返回 false，由 main 弹提示窗。
//!
//! 注：`try_write` 的冲突只在**跨进程**时成立（Linux 上 POSIX 记录锁按进程
//! 合并），故这里没有同进程单测；需以双进程集成测试验证。

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use fd_lock::RwLock;

static ACQUIRED: OnceLock<()> = OnceLock::new();

/// 单实例转发端口（仅本机回环）。
const FORWARD_PORT: u16 = 45109;
/// 主实例收到的待打开路径批次（由 UI 轮询取出并打开）。
static INBOX: Mutex<Vec<Vec<PathBuf>>> = Mutex::new(Vec::new());

/// 编码路径列表：`u32 count` + 每项 `u32 len + utf8 bytes`。
pub fn encode_args(paths: &[PathBuf]) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(&(paths.len() as u32).to_be_bytes());
    for path in paths {
        let text = path.to_string_lossy();
        let bytes = text.as_bytes();
        buf.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        buf.extend_from_slice(bytes);
    }
    buf
}

/// 解码路径列表（容错：截断则返回已解出的部分）。
pub fn decode_args(bytes: &[u8]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if bytes.len() < 4 {
        return out;
    }
    let count = u32::from_be_bytes(bytes[0..4].try_into().unwrap()) as usize;
    let mut i = 4;
    for _ in 0..count {
        if i + 4 > bytes.len() {
            break;
        }
        let len = u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
        i += 4;
        if i + len > bytes.len() {
            break;
        }
        out.push(PathBuf::from(
            String::from_utf8_lossy(&bytes[i..i + len]).into_owned(),
        ));
        i += len;
    }
    out
}

/// 二次启动：把文件参数转发给已运行的主实例；成功返回 true。
pub fn forward_args(paths: &[PathBuf]) -> bool {
    if paths.is_empty() {
        return false;
    }
    let Ok(addr) = format!("127.0.0.1:{FORWARD_PORT}").parse() else {
        return false;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    stream.write_all(&encode_args(paths)).is_ok()
}

/// 主实例：后台监听本机回环，收到路径批次就放进 INBOX 等 UI 轮询。
pub fn start_listener() {
    std::thread::spawn(|| {
        let Ok(listener) = TcpListener::bind(("127.0.0.1", FORWARD_PORT)) else {
            return; // 端口占用等：静默降级（不影响主功能）
        };
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
            let mut buf = Vec::new();
            if stream.read_to_end(&mut buf).is_ok() {
                let paths = decode_args(&buf);
                if !paths.is_empty()
                    && let Ok(mut inbox) = INBOX.lock()
                {
                    inbox.push(paths);
                }
            }
        }
    });
}

/// UI 轮询：取出当前累积的路径批次。
pub fn drain_inbox() -> Vec<Vec<PathBuf>> {
    INBOX
        .lock()
        .map(|mut inbox| std::mem::take(&mut *inbox))
        .unwrap_or_default()
}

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
    if try_lock_at(&lock_path) {
        let _ = ACQUIRED.set(());
        true
    } else {
        false
    }
}

/// 尝试对指定锁文件取得独占写锁；成功则一直持有到进程退出（`guard` 被 forget）。
///
/// 打开失败时返回 `true`（不阻塞启动）。独立成函数便于 headless 测试。
fn try_lock_at(lock_path: &Path) -> bool {
    let Ok(file) = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock_path)
    else {
        return true;
    };
    let mut lock = RwLock::new(file);
    match lock.try_write() {
        Ok(guard) => {
            std::mem::forget(guard);
            true
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_roundtrip_including_unicode() {
        let paths = vec![
            PathBuf::from("/a/b.txt"),
            PathBuf::from("/c/中文目录/x.rs"),
            PathBuf::from("rel/path.rs"),
        ];
        assert_eq!(decode_args(&encode_args(&paths)), paths);
    }

    #[test]
    fn encode_empty_is_four_zero_bytes_and_decodes_empty() {
        assert_eq!(encode_args(&[]), vec![0, 0, 0, 0]);
        assert!(decode_args(&[]).is_empty());
    }

    #[test]
    fn decode_tolerates_truncated_input() {
        // count=1 但缺长度/数据
        assert!(decode_args(&[0, 0, 0, 1, 0, 0, 0, 9]).is_empty());
    }
}
