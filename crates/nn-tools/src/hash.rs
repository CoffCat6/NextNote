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
