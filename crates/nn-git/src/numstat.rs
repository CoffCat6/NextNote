//! 解析 `git diff --numstat`（每文件 +N −M 统计）。
//!
//! 普通输出每行 `added<TAB>removed<TAB>path`；二进制为 `-` `-`。
//! 重命名在非 `-z` 模式下写成 `old => new`（或花括号缩写），这里保留原文，
//! 由 UI 侧尽力匹配展示。

use std::path::PathBuf;

/// 单文件行数统计。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumStat {
    pub path: PathBuf,
    /// 二进制文件为 `None`。
    pub added: Option<u32>,
    pub removed: Option<u32>,
}

impl NumStat {
    pub fn is_binary(&self) -> bool {
        self.added.is_none() || self.removed.is_none()
    }
}

/// 解析 numstat 文本。
pub fn parse_numstat(text: &str) -> Vec<NumStat> {
    let mut stats = Vec::new();
    for line in text.lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let path = path.trim();
        if path.is_empty() {
            continue;
        }
        let added = added.trim().parse::<u32>().ok();
        let removed = removed.trim().parse::<u32>().ok();
        stats.push(NumStat {
            path: PathBuf::from(path),
            added,
            removed,
        });
    }
    stats
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_text_and_binary_stats() {
        let text = "3\t1\tsrc/a.rs\n-\t-\timg.png\n0\t0\told => new\n";
        let stats = parse_numstat(text);
        assert_eq!(stats.len(), 3);
        assert_eq!(stats[0].added, Some(3));
        assert_eq!(stats[0].removed, Some(1));
        assert_eq!(stats[0].path, PathBuf::from("src/a.rs"));
        assert!(stats[1].is_binary());
        assert_eq!(stats[2].path, PathBuf::from("old => new"));
    }

    #[test]
    fn ignores_malformed_lines() {
        assert!(parse_numstat("garbage\n1\t2\n\t\t\n").is_empty());
    }
}
