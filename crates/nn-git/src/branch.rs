//! 解析 `git for-each-ref` 的分支列表。
//!
//! 命令格式见 [`crate::command::argv_branches`]：
//! `%(refname:short)%x1f%(HEAD)%x1e`，当前分支的 HEAD 字段为 `*`。

/// 一个本地分支。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchInfo {
    pub name: String,
    pub current: bool,
    /// 上游分支名（无则为 None）。
    pub upstream: Option<String>,
    /// 与上游的差异标记（如 `ahead 2`、`behind 1`、`=`）。
    pub track: String,
}

/// 本地标签。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagInfo {
    pub name: String,
    /// 注释标签（annotated tag，objecttype = `tag`）；轻量标签为 false。
    pub annotated: bool,
}

/// 解析分支记录流。
pub fn parse_branches(output: &[u8]) -> Vec<BranchInfo> {
    let text = String::from_utf8_lossy(output);
    let mut branches = Vec::new();
    for record in text.split('\x1e') {
        let record = record.trim_start_matches(['\n', '\r']);
        if record.is_empty() {
            continue;
        }
        let mut fields = record.split('\x1f');
        let Some(name) = fields.next() else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let current = fields.next().is_some_and(|head| head.trim() == "*");
        let upstream = fields
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let track = fields.next().unwrap_or_default().trim().to_string();
        branches.push(BranchInfo {
            name: name.to_string(),
            current,
            upstream,
            track,
        });
    }
    branches
}

/// 解析标签记录流。
pub fn parse_tags(output: &[u8]) -> Vec<TagInfo> {
    let text = String::from_utf8_lossy(output);
    let mut tags = Vec::new();
    for record in text.split('\x1e') {
        let record = record.trim_start_matches(['\n', '\r']);
        if record.is_empty() {
            continue;
        }
        let mut fields = record.split('\x1f');
        let Some(name) = fields.next() else {
            continue;
        };
        if !name.is_empty() {
            let annotated = fields.next().is_some_and(|kind| kind.trim() == "tag");
            tags.push(TagInfo {
                name: name.to_string(),
                annotated,
            });
        }
    }
    tags
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_branches_with_current_marker() {
        let out = "main\x1f*\x1forigin/main\x1fahead\x1e\nfeature\x1f\x1f\x1e\ndev\x1f \x1f \x1e\n";
        let branches = parse_branches(out.as_bytes());
        assert_eq!(branches.len(), 3);
        assert_eq!(branches[0].name, "main");
        assert!(branches[0].current);
        assert_eq!(branches[1].name, "feature");
        assert!(!branches[1].current);
        assert_eq!(branches[0].upstream.as_deref(), Some("origin/main"));
        assert_eq!(branches[0].track, "ahead");
    }

    #[test]
    fn empty_output_is_empty() {
        assert!(parse_branches(b"").is_empty());
    }
}

#[cfg(test)]
mod tag_tests {
    use super::parse_tags;

    #[test]
    fn parse_tags_marks_annotated_by_objecttype() {
        let out = b"v1\x1ftag\x1ev2\x1fcommit\x1e";
        let tags = parse_tags(out);
        assert_eq!(tags.len(), 2);
        assert!(tags[0].annotated, "objecttype=tag 视为注释标签");
        assert!(!tags[1].annotated, "objecttype=commit 视为轻量标签");
    }
}
