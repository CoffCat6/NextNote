//! 解析 `git stash list --format=%gd%x1f%gs%x1f%cr%x1e`。

/// 一条 stash 记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StashEntry {
    /// 选择器（如 `stash@{0}`）。
    pub selector: String,
    /// 消息（`WIP on main: ...` 或自定义）。
    pub message: String,
    /// 相对时间（如 `2 hours ago`）。
    pub relative_time: String,
}

/// 解析 stash 列表。
pub fn parse_stash_list(output: &[u8]) -> Vec<StashEntry> {
    let text = String::from_utf8_lossy(output);
    let mut entries = Vec::new();
    for record in text.split('\x1e') {
        let record = record.trim_start_matches(['\n', '\r']);
        if record.is_empty() {
            continue;
        }
        let mut fields = record.split('\x1f');
        let (Some(selector), Some(message)) = (fields.next(), fields.next()) else {
            continue;
        };
        if selector.is_empty() {
            continue;
        }
        entries.push(StashEntry {
            selector: selector.to_string(),
            message: message.to_string(),
            relative_time: fields.next().unwrap_or_default().trim().to_string(),
        });
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_stash_records() {
        let out = "stash@{0}\x1fWIP on main: abc123 commit\x1f2 hours ago\x1e\nstash@{1}\x1fWIP on dev\x1fa day ago\x1e\n";
        let entries = parse_stash_list(out.as_bytes());
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].selector, "stash@{0}");
        assert_eq!(entries[0].relative_time, "2 hours ago");
        assert_eq!(entries[1].selector, "stash@{1}");
    }
}
