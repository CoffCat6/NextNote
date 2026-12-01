//! UUID 生成：v4（随机）/ v7（时间有序），批量。

use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UuidVersion {
    V4,
    V7,
}

/// 生成一个 UUID（小写连字符格式）。
pub fn generate(version: UuidVersion) -> String {
    match version {
        UuidVersion::V4 => Uuid::new_v4(),
        UuidVersion::V7 => Uuid::now_v7(),
    }
    .to_string()
}

/// 批量生成（1–1000）。
pub fn generate_batch(version: UuidVersion, count: usize) -> Vec<String> {
    let count = count.clamp(1, 1000);
    (0..count).map(|_| generate(version)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v4_format_and_uniqueness() {
        let first = generate(UuidVersion::V4);
        assert_eq!(first.len(), 36);
        assert!(first.chars().filter(|c| *c == '-').count() == 4);
        // 版本位：第 13 个字符是 '4'
        assert!(first.starts_with(|_: char| true) && first.as_bytes()[14] == b'4');
        let batch = generate_batch(UuidVersion::V4, 100);
        let unique: std::collections::HashSet<_> = batch.iter().collect();
        assert_eq!(unique.len(), 100, "批量 v4 应互不相同");
    }

    #[test]
    fn v7_version_nibble_and_monotonic_prefix() {
        let a = generate(UuidVersion::V7);
        assert_eq!(a.as_bytes()[14], b'7', "版本位是 7");
        // v7 前 48 位是毫秒时间戳：连续生成的两个 v7 时间戳非降
        let ts = |s: &str| {
            let hex: String = s.chars().filter(|c| *c != '-').collect();
            u64::from_str_radix(&hex[..12], 16).unwrap()
        };
        let b = generate(UuidVersion::V7);
        assert!(ts(&b) >= ts(&a), "v7 时间前缀单调不减");
    }

    #[test]
    fn batch_count_clamped() {
        assert_eq!(generate_batch(UuidVersion::V4, 0).len(), 1);
        assert_eq!(generate_batch(UuidVersion::V4, 5000).len(), 1000);
    }
}
