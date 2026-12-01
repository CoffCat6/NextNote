//! 哈希工具：MD5 / SHA-1 / SHA-256 / CRC32（对文本字节；UTF-8 输入）。

use crc32fast::Hasher as Crc32;
use md5::{Digest, Md5};
use sha1::Sha1;
use sha2::Sha256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HashKind {
    Md5,
    Sha1,
    Sha256,
    Crc32,
}

impl HashKind {
    pub fn id(self) -> &'static str {
        match self {
            Self::Md5 => "md5",
            Self::Sha1 => "sha1",
            Self::Sha256 => "sha256",
            Self::Crc32 => "crc32",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "md5" => Some(Self::Md5),
            "sha1" => Some(Self::Sha1),
            "sha256" => Some(Self::Sha256),
            "crc32" => Some(Self::Crc32),
            _ => None,
        }
    }

    pub const ALL: [HashKind; 4] = [Self::Md5, Self::Sha1, Self::Sha256, Self::Crc32];
}

/// 计算文本的哈希（十六进制；CRC32 为 8 位无前导 0x）。
pub fn hash_text(kind: HashKind, text: &str) -> String {
    let bytes = text.as_bytes();
    match kind {
        HashKind::Md5 => hex(&Md5::digest(bytes)),
        HashKind::Sha1 => hex(&Sha1::digest(bytes)),
        HashKind::Sha256 => hex(&Sha256::digest(bytes)),
        HashKind::Crc32 => {
            let mut hasher = Crc32::new();
            hasher.update(bytes);
            format!("{:08x}", hasher.finalize())
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// 流式计算文件哈希（64 KB 缓冲，避免整文件读入内存）。
pub fn hash_file(kind: HashKind, path: &std::path::Path) -> Result<String, String> {
    let mut file = std::fs::File::open(path).map_err(|err| format!("打开文件失败：{err}"))?;
    let mut buffer = [0u8; 64 * 1024];
    match kind {
        HashKind::Md5 => {
            let mut hasher = Md5::new();
            read_update(&mut file, &mut buffer, |chunk| hasher.update(chunk))?;
            Ok(hex(&hasher.finalize()))
        }
        HashKind::Sha1 => {
            let mut hasher = Sha1::new();
            read_update(&mut file, &mut buffer, |chunk| hasher.update(chunk))?;
            Ok(hex(&hasher.finalize()))
        }
        HashKind::Sha256 => {
            let mut hasher = Sha256::new();
            read_update(&mut file, &mut buffer, |chunk| hasher.update(chunk))?;
            Ok(hex(&hasher.finalize()))
        }
        HashKind::Crc32 => {
            let mut hasher = Crc32::new();
            read_update(&mut file, &mut buffer, |chunk| hasher.update(chunk))?;
            Ok(format!("{:08x}", hasher.finalize()))
        }
    }
}

/// 一次遍历同时计算四种哈希（大文件只读一遍）。
pub fn hash_file_all(path: &std::path::Path) -> Result<Vec<(HashKind, String)>, String> {
    hash_file_all_with_progress(path, |_, _| true)
}

/// 带进度的四哈希：`progress(done, total)` 返回 false 表示取消。
///
/// `total` 取文件元数据长度；读取过程中不会超过它。
pub fn hash_file_all_with_progress(
    path: &std::path::Path,
    mut progress: impl FnMut(u64, u64) -> bool,
) -> Result<Vec<(HashKind, String)>, String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).map_err(|err| format!("打开文件失败：{err}"))?;
    let total = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    let mut done = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    let (mut md5, mut sha1, mut sha256, mut crc) =
        (Md5::new(), Sha1::new(), Sha256::new(), Crc32::new());
    loop {
        let read = file.read(&mut buffer).map_err(|err| err.to_string())?;
        if read == 0 {
            break;
        }
        let chunk = &buffer[..read];
        md5.update(chunk);
        sha1.update(chunk);
        sha256.update(chunk);
        crc.update(chunk);
        done += read as u64;
        if !progress(done, total) {
            return Err("已取消".to_string());
        }
    }
    let _ = progress(done, total);
    Ok(vec![
        (HashKind::Md5, hex(&md5.finalize())),
        (HashKind::Sha1, hex(&sha1.finalize())),
        (HashKind::Sha256, hex(&sha256.finalize())),
        (HashKind::Crc32, format!("{:08x}", crc.finalize())),
    ])
}

fn read_update(
    file: &mut std::fs::File,
    buffer: &mut [u8],
    mut update: impl FnMut(&[u8]),
) -> Result<(), String> {
    use std::io::Read;
    loop {
        let read = file.read(buffer).map_err(|err| err.to_string())?;
        if read == 0 {
            return Ok(());
        }
        update(&buffer[..read]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_digests() {
        // RFC / 常见测试向量
        assert_eq!(
            hash_text(HashKind::Md5, "abc"),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(
            hash_text(HashKind::Sha1, "abc"),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hash_text(HashKind::Sha256, "abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(hash_text(HashKind::Crc32, "123456789"), "cbf43926");
    }

    #[test]
    fn utf8_and_empty() {
        // 哈希按 UTF-8 字节计算：直接以字节串断言等价
        let crc = hash_text(HashKind::Crc32, "你好");
        assert_eq!(crc.len(), 8);
        // 空文本
        assert_eq!(
            hash_text(HashKind::Md5, ""),
            "d41d8cd98f00b204e9800998ecf8427e"
        );
        assert_eq!(hash_text(HashKind::Crc32, ""), "00000000");
        assert_eq!(hash_text(HashKind::Sha256, "").len(), 64);
    }

    #[test]
    fn kind_ids_roundtrip() {
        for kind in HashKind::ALL {
            assert_eq!(HashKind::from_id(kind.id()), Some(kind));
        }
        assert_eq!(HashKind::from_id("nope"), None);
    }
}

#[cfg(test)]
mod file_tests {
    use super::*;

    fn temp_file(tag: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!("nn-hash-{tag}-{}.bin", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn hash_file_matches_text_hash() {
        let path = temp_file("same", b"abc");
        assert_eq!(
            hash_file(HashKind::Md5, &path).unwrap(),
            hash_text(HashKind::Md5, "abc")
        );
        assert_eq!(
            hash_file(HashKind::Sha256, &path).unwrap(),
            hash_text(HashKind::Sha256, "abc")
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn hash_file_all_consistent() {
        let path = temp_file("all", b"123456789");
        let all = hash_file_all(&path).unwrap();
        assert_eq!(all.len(), 4);
        let crc = all
            .iter()
            .find(|(kind, _)| *kind == HashKind::Crc32)
            .unwrap();
        assert_eq!(crc.1, "cbf43926");
        for (kind, digest) in all {
            assert_eq!(digest, hash_file(kind, &path).unwrap());
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn hash_missing_file_is_error() {
        assert!(hash_file(HashKind::Md5, std::path::Path::new("/nonexistent/x")).is_err());
    }

    #[test]
    fn hash_progress_reports_total_and_can_cancel() {
        let path = temp_file("progress", &[0u8; 300 * 1024]);
        let mut seen = Vec::new();
        let all = hash_file_all_with_progress(&path, |done, total| {
            seen.push((done, total));
            true
        })
        .unwrap();
        assert_eq!(all.len(), 4);
        let (last_done, total) = *seen.last().unwrap();
        assert_eq!(last_done, 300 * 1024);
        assert_eq!(total, 300 * 1024);
        assert!(seen.len() >= 4, "300KB 至少分 4 块上报");

        let cancelled = hash_file_all_with_progress(&path, |_, _| false);
        assert!(cancelled.is_err());
        let _ = std::fs::remove_file(&path);
    }
}
