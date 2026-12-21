//! 平台约定（跨平台适配方案 D1/D3/D5）：用户目录、系统字体路径、
//! 文件名校验与路径比较键。
//!
//! 全部用户目录与平台敏感路径判断集中在本 crate，其余代码禁止直接读取
//! `HOME` / `XDG_*` / `%APPDATA%` 等环境变量（开发约定检查点 1 的门禁）。
//! 纯 std 实现、零依赖；Linux 行为与历史实现保持一致。

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

// ---------------------------------------------------------------------------
// 用户目录
// ---------------------------------------------------------------------------

/// 主目录；缺失时回退当前目录（保持历史行为）。
/// Windows 下优先 `USERPROFILE`（GUI 进程通常没有 `HOME`）。
pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 配置目录重定向（真实窗口自测用：不读写用户的 settings / keybindings / snippets）。
static CONFIG_DIR_OVERRIDE: OnceLock<PathBuf> = OnceLock::new();

/// 把本进程的配置目录重定向到 `dir`（仅首次调用生效，返回是否生效）。
pub fn override_config_dir(dir: PathBuf) -> bool {
    CONFIG_DIR_OVERRIDE.set(dir).is_ok()
}

/// 配置目录（settings.json 所在）。
///
/// * Linux 等：`$XDG_CONFIG_HOME/nextnote` → `~/.config/nextnote`
/// * macOS：`~/Library/Application Support/NextNote`
/// * Windows：`%APPDATA%/NextNote`
///
/// 自测进程可用 [`override_config_dir`] 重定向到临时目录。
pub fn config_dir() -> PathBuf {
    if let Some(dir) = CONFIG_DIR_OVERRIDE.get() {
        return dir.clone();
    }
    default_config_dir()
}

#[cfg(target_os = "macos")]
fn default_config_dir() -> PathBuf {
    home_dir()
        .join("Library")
        .join("Application Support")
        .join("NextNote")
}

#[cfg(target_os = "windows")]
fn default_config_dir() -> PathBuf {
    known_dir("APPDATA", "AppData/Roaming").join("NextNote")
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn default_config_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"));
    base.join("nextnote")
}

/// 数据目录（secret 密钥所在）。
///
/// * Linux 等：`$XDG_DATA_HOME/nextnote` → `~/.local/share/nextnote`
/// * macOS / Windows：与配置目录相同（两平台惯例不区分 config/data）
#[cfg(target_os = "macos")]
pub fn data_dir() -> PathBuf {
    config_dir()
}

#[cfg(target_os = "windows")]
pub fn data_dir() -> PathBuf {
    config_dir()
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local/share"));
    base.join("nextnote")
}

/// 缓存目录（recovery / session / recents 所在）。
///
/// * Linux 等：`$XDG_CACHE_HOME/nextnote` → `~/.cache/nextnote`
/// * macOS：`~/Library/Caches/NextNote`
/// * Windows：`%LOCALAPPDATA%/NextNote`
#[cfg(target_os = "macos")]
pub fn cache_dir() -> PathBuf {
    home_dir().join("Library").join("Caches").join("NextNote")
}

#[cfg(target_os = "windows")]
pub fn cache_dir() -> PathBuf {
    known_dir("LOCALAPPDATA", "AppData/Local").join("NextNote")
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".cache"));
    base.join("nextnote")
}

/// Windows 下读取已知目录环境变量，缺失时按 home 相对路径兜底。
#[cfg(target_os = "windows")]
fn known_dir(env_key: &str, home_relative: &str) -> PathBuf {
    std::env::var_os(env_key)
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(home_relative))
}

// ---------------------------------------------------------------------------
// 系统字体目录（PDF 导出字体收集）
// ---------------------------------------------------------------------------

/// 递归收集用的系统字体根目录（pdf.rs `collect_system_fonts` 的输入）。
pub fn font_dirs() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        vec![
            PathBuf::from("/System/Library/Fonts"),
            PathBuf::from("/Library/Fonts"),
            home_dir().join("Library/Fonts"),
        ]
    }
    #[cfg(target_os = "windows")]
    {
        let windir = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        vec![
            windir.join("Fonts"),
            known_dir("LOCALAPPDATA", "AppData/Local")
                .join("Microsoft")
                .join("Windows")
                .join("Fonts"),
        ]
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        vec![
            PathBuf::from("/usr/share/fonts"),
            PathBuf::from("/usr/local/share/fonts"),
            home_dir().join(".local/share/fonts"),
            home_dir().join(".fonts"),
        ]
    }
}

// ---------------------------------------------------------------------------
// 文件名校验与路径比较键
// ---------------------------------------------------------------------------

/// 校验单个文件名（不含目录部分）是否合法；新建/重命名/创建副本入口调用。
///
/// 所有平台统一拒绝：空名、`.`、`..`、包含 `/` 或 NUL；
/// Unix 额外拒绝超长（>255 字节）；Windows 额外拒绝非法字符、
/// 保留设备名（CON/PRN/AUX/NUL/COM1-9/LPT1-9）与结尾的点/空格。
pub fn validate_filename(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("文件名不能为空".into());
    }
    if name == "." || name == ".." {
        return Err("文件名不能是 . 或 ..".into());
    }
    if name.contains('/') || name.contains('\0') {
        return Err("文件名不能包含 / 或空字符".into());
    }
    #[cfg(not(target_os = "windows"))]
    if name.len() > 255 {
        return Err(format!(
            "文件名超过 255 字节上限（当前 {} 字节）",
            name.len()
        ));
    }
    #[cfg(target_os = "windows")]
    {
        const INVALID: [char; 9] = ['<', '>', ':', '"', '\\', '|', '?', '*', '/'];
        if let Some(ch) = name
            .chars()
            .find(|c| INVALID.contains(c) || (*c as u32) < 32)
        {
            return Err(format!("文件名包含 Windows 非法字符 {ch:?}"));
        }
        if name.len() > 255 {
            return Err(format!(
                "文件名超过 255 字符上限（当前 {} 字符）",
                name.len()
            ));
        }
        let stem = Path::new(name)
            .file_stem()
            .map(|s| s.to_string_lossy().to_uppercase())
            .unwrap_or_default();
        if is_windows_reserved(&stem) {
            return Err(format!("文件名使用了 Windows 保留设备名 {stem}"));
        }
        if name.ends_with('.') || name.ends_with(' ') {
            return Err("Windows 文件名不能以点或空格结尾".into());
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn is_windows_reserved(stem: &str) -> bool {
    const RESERVED: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    RESERVED.contains(&stem)
}

/// 路径比较键：Windows 与 macOS（默认大小写不敏感文件系统）统一小写，
/// 其余平台原样返回。工作区/标签/最近文件的去重统一走本函数。
pub fn normalize_path_key(path: &Path) -> String {
    let key = path.to_string_lossy().into_owned();
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    return key.to_lowercase();
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    key
}

/// 在系统文件管理器中显示文件 / 目录。
///
/// Linux 打开父目录（桌面环境通常不支持“选中文件”协议）；macOS 用
/// `open -R` 定位文件；Windows 用 `explorer /select,`。只负责拉起进程，
/// 不等待，也不保证文件管理器一定打开了对应位置。
pub fn reveal_in_file_manager(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let target = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        std::process::Command::new("xdg-open")
            .arg(target)
            .spawn()
            .map(|_| ())
            .map_err(|err| err.to_string())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|err| err.to_string())
    }
    #[cfg(target_os = "windows")]
    {
        use std::ffi::OsString;
        let mut command = std::process::Command::new("explorer");
        if path.is_dir() {
            command.arg(path);
        } else {
            let mut arg = OsString::from("/select,");
            arg.push(path.as_os_str());
            command.arg(arg);
        }
        command.spawn().map(|_| ()).map_err(|err| err.to_string())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = path;
        Err("当前平台不支持打开文件管理器".to_string())
    }
}

// ---------------------------------------------------------------------------
// 回收站（尽力而为；失败由调用方降级为永久删除）
// ---------------------------------------------------------------------------

/// 当前平台把路径移入回收站的候选命令（按优先级）。空 = 无内置方案。
pub fn trash_candidates(path: &Path) -> Vec<(String, Vec<String>)> {
    let p = path.display().to_string();
    #[cfg(target_os = "linux")]
    {
        vec![
            ("gio".to_string(), vec!["trash".to_string(), p.clone()]),
            ("trash-put".to_string(), vec![p]),
        ]
    }
    #[cfg(target_os = "macos")]
    {
        vec![(
            "osascript".to_string(),
            vec![
                "-e".to_string(),
                format!("tell application \"Finder\" to delete POSIX file \"{p}\""),
            ],
        )]
    }
    #[cfg(target_os = "windows")]
    {
        vec![(
            "powershell".to_string(),
            vec![
                "-NoProfile".to_string(),
                "-Command".to_string(),
                format!(
                    "Add-Type -AssemblyName Microsoft.VisualBasic;[Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile('{p}','OnlyErrorDialogs','SendToRecycleBin')"
                ),
            ],
        )]
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = p;
        Vec::new()
    }
}

/// 尝试把路径移到系统回收站；成功返回 true，否则 false（调用方降级永久删除）。
pub fn move_to_trash(path: &Path) -> bool {
    for (program, args) in trash_candidates(path) {
        if let Ok(status) = std::process::Command::new(&program).args(&args).status()
            && status.success()
        {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trash_candidates_have_program_and_args() {
        let candidates = trash_candidates(Path::new("/tmp/example.txt"));
        assert!(!candidates.is_empty());
        for (program, args) in &candidates {
            assert!(!program.is_empty());
            assert!(!args.is_empty());
        }
        #[cfg(target_os = "linux")]
        {
            assert!(
                candidates
                    .iter()
                    .any(|(p, _)| p == "gio" || p == "trash-put")
            );
        }
    }

    #[test]
    fn validate_rejects_universal_bad_names() {
        assert!(validate_filename("").is_err());
        assert!(validate_filename(".").is_err());
        assert!(validate_filename("..").is_err());
        assert!(validate_filename("a/b.md").is_err());
        assert!(validate_filename("a\0b").is_err());
        // 超长：256 字节
        assert!(validate_filename(&"x".repeat(256)).is_err());
    }

    #[test]
    fn validate_accepts_normal_names() {
        assert!(validate_filename("笔记.md").is_ok());
        assert!(validate_filename("a b (2).md").is_ok());
        assert!(validate_filename(".hidden").is_ok());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn validate_windows_specific() {
        assert!(validate_filename("a:b.md").is_err());
        assert!(validate_filename("con.md").is_err());
        assert!(validate_filename("COM1").is_err());
        assert!(validate_filename("name.").is_err());
        assert!(validate_filename("name ").is_err());
        assert!(validate_filename("名字|测试").is_err());
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn validate_unix_allows_windows_only_invalid() {
        // 冒号/反斜杠在 Unix 是合法文件名（校验属平台语义差异）
        assert!(validate_filename("a:b.md").is_ok());
        assert!(validate_filename("con.md").is_ok());
    }

    #[test]
    fn path_key_normalization() {
        let p = Path::new("/tmp/笔记/Readme.MD");
        if cfg!(any(target_os = "windows", target_os = "macos")) {
            assert_eq!(normalize_path_key(p), "/tmp/笔记/readme.md");
        } else {
            assert_eq!(normalize_path_key(p), "/tmp/笔记/Readme.MD");
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    #[test]
    fn linux_dirs_follow_xdg() {
        // edition 2024 下 set_var 为 unsafe，仅测试内使用
        unsafe {
            std::env::set_var("XDG_CONFIG_HOME", "/tmp/xdg-conf");
            std::env::set_var("XDG_DATA_HOME", "/tmp/xdg-data");
            std::env::set_var("XDG_CACHE_HOME", "/tmp/xdg-cache");
        }
        assert_eq!(config_dir(), PathBuf::from("/tmp/xdg-conf/nextnote"));
        assert_eq!(data_dir(), PathBuf::from("/tmp/xdg-data/nextnote"));
        assert_eq!(cache_dir(), PathBuf::from("/tmp/xdg-cache/nextnote"));
        unsafe {
            std::env::remove_var("XDG_CONFIG_HOME");
            std::env::remove_var("XDG_DATA_HOME");
            std::env::remove_var("XDG_CACHE_HOME");
        }
    }

    #[test]
    fn font_dirs_not_empty() {
        assert!(!font_dirs().is_empty());
        assert!(
            font_dirs()
                .iter()
                .all(|d| d.is_absolute() || d.starts_with(home_dir()))
        );
    }
}
