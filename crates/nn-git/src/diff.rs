//! 解析 `git diff --no-color --no-ext-diff --unified=3` 的 unified 文本。
//!
//! 只负责结构化，不计算 diff（Git 自己算，保证与命令行一致）。
//! 支持多文件 `diff --git` 分组、`@@` hunk、`+/-/空格` 行、二进制提示。

use std::path::PathBuf;

use crate::model::{DiffFile, DiffHunk, DiffLine, DiffTag};

/// 解析 unified diff 文本为按文件分组的 hunks。
pub fn parse_unified_diff(text: &str) -> Vec<DiffFile> {
    let mut files: Vec<DiffFile> = Vec::new();
    let mut current: Option<DiffFile> = None;
    let mut hunk: Option<DiffHunk> = None;

    for raw in text.lines() {
        if let Some(rest) = raw.strip_prefix("diff --git ") {
            // 先收尾当前 hunk 与文件
            if let Some(h) = hunk.take()
                && let Some(f) = current.as_mut()
            {
                f.hunks.push(h);
            }
            if let Some(f) = current.take() {
                files.push(f);
            }
            let (old_path, new_path) = split_diff_git(rest);
            current = Some(DiffFile {
                path: new_path
                    .clone()
                    .unwrap_or_else(|| old_path.clone().unwrap_or_default()),
                old_path,
                binary: false,
                hunks: Vec::new(),
            });
        } else if raw.starts_with("Binary files ") {
            if let Some(f) = current.as_mut() {
                f.binary = true;
                f.hunks.push(DiffHunk {
                    old_start: 0,
                    new_start: 0,
                    lines: vec![DiffLine {
                        tag: DiffTag::Binary,
                        new_line: None,
                        old_line: None,
                        text: raw.to_string(),
                    }],
                });
            }
        } else if let Some(rest) = raw.strip_prefix("@@ ") {
            if let Some(h) = hunk.take()
                && let Some(f) = current.as_mut()
            {
                f.hunks.push(h);
            }
            let (old_start, new_start) = parse_hunk_header(rest);
            hunk = Some(DiffHunk {
                old_start,
                new_start,
                lines: Vec::new(),
            });
        } else if let Some(rest) = raw.strip_prefix("--- ") {
            if let Some(f) = current.as_mut()
                && f.old_path.is_none()
            {
                f.old_path = path_after_prefix(rest, "a/");
                if f.path.as_os_str().is_empty() {
                    f.path = f.old_path.clone().unwrap_or_default();
                }
            }
        } else if let Some(rest) = raw.strip_prefix("+++ ") {
            if let Some(f) = current.as_mut()
                && f.path.as_os_str().is_empty()
            {
                f.path = path_after_prefix(rest, "b/")
                    .unwrap_or_else(|| f.old_path.clone().unwrap_or_default());
            }
        } else if let Some(h) = hunk.as_mut() {
            push_diff_line(h, raw);
        }
    }

    if let Some(h) = hunk.take()
        && let Some(f) = current.as_mut()
    {
        f.hunks.push(h);
    }
    if let Some(f) = current.take() {
        files.push(f);
    }

    files.retain(|f| !f.is_empty() || f.old_path.is_some() || f.binary);
    files
}

/// 从 ` a/old b/new` 提取新旧路径（路径内空格由调用方以 `-z` 规避；v1 按首个空白切分）。
fn split_diff_git(rest: &str) -> (Option<PathBuf>, Option<PathBuf>) {
    let Some(b_pos) = rest.find(" b/") else {
        return (None, None);
    };
    let (old_part, new_part) = rest.split_at(b_pos);
    let old = old_part
        .strip_prefix(" a/")
        .or_else(|| old_part.strip_prefix("a/"))
        .map(PathBuf::from);
    let new = new_part
        .strip_prefix(" b/")
        .or_else(|| new_part.strip_prefix("b/"))
        .map(PathBuf::from);
    (old, new)
}

fn path_after_prefix(s: &str, prefix: &str) -> Option<PathBuf> {
    s.strip_prefix(prefix)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
}

/// `@@ -12,3 +14,4 @@ optional context` → (12, 14)；省略行数时按 1 行。
fn parse_hunk_header(rest: &str) -> (usize, usize) {
    let Some(dash) = rest.find('-') else {
        return (0, 0);
    };
    let plus = rest[dash + 1..].find('+').unwrap_or(rest.len() - dash - 1);
    let old = parse_range(&rest[dash + 1..dash + 1 + plus]);
    let new = parse_range(&rest[dash + 1 + plus + 1..]);
    (old, new)
}

fn parse_range(s: &str) -> usize {
    let s = s.trim_end_matches(' ').trim_end_matches(',');
    // 形如 "12,3" 或 "12"
    let s = s.split(',').next().unwrap_or("0");
    s.parse::<usize>().unwrap_or(0).max(1)
}

fn push_diff_line(hunk: &mut DiffHunk, raw: &str) {
    let Some(tag) = raw.as_bytes().first().copied() else {
        return;
    };
    let text = raw.get(1..).unwrap_or("").to_string();
    match tag {
        b'+' => hunk.lines.push(DiffLine {
            tag: DiffTag::Insert,
            new_line: next_line(hunk, true),
            old_line: None,
            text,
        }),
        b'-' => hunk.lines.push(DiffLine {
            tag: DiffTag::Delete,
            new_line: None,
            old_line: next_line(hunk, false),
            text,
        }),
        b' ' => hunk.lines.push(DiffLine {
            tag: DiffTag::Equal,
            new_line: next_line(hunk, true),
            old_line: next_line(hunk, false),
            text,
        }),
        _ => {}
    }
}

/// 当前 hunk 内已处理的行数 → 下一行号（删除行只推进 old，新增行只推进 new）。
fn next_line(hunk: &DiffHunk, new_side: bool) -> Option<usize> {
    let count = if new_side {
        hunk.lines.iter().filter(|l| l.new_line.is_some()).count()
    } else {
        hunk.lines.iter().filter(|l| l.old_line.is_some()).count()
    };
    Some(count + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
diff --git a/src/main.rs b/src/main.rs
index 1111..2222 100644
--- a/src/main.rs
+++ b/src/main.rs
@@ -1,3 +1,4 @@
 fn main() {
-    println!(\"old\");
+    println!(\"new\");
+    extra();
 }
";

    #[test]
    fn parses_hunks_and_lines() {
        let files = parse_unified_diff(SAMPLE);
        assert_eq!(files.len(), 1);
        let f = &files[0];
        assert_eq!(f.path, PathBuf::from("src/main.rs"));
        assert_eq!(f.hunks.len(), 1);
        assert_eq!(f.added(), 2);
        assert_eq!(f.removed(), 1);
        let h = &f.hunks[0];
        assert_eq!(h.old_start, 1);
        assert_eq!(h.new_start, 1);
        assert_eq!(h.lines[0].tag, DiffTag::Equal);
        assert_eq!(h.lines[1].tag, DiffTag::Delete);
        assert_eq!(h.lines[2].tag, DiffTag::Insert);
        assert_eq!(h.lines[3].new_line, Some(3));
        assert_eq!(h.lines[1].old_line, Some(2));
    }

    #[test]
    fn parses_rename_diff() {
        let text = "diff --git a/old.rs b/new.rs\nsimilarity index 90%\nrename from old.rs\nrename to new.rs\n";
        let files = parse_unified_diff(text);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, PathBuf::from("new.rs"));
        assert_eq!(files[0].old_path, Some(PathBuf::from("old.rs")));
    }

    #[test]
    fn parses_binary_diff() {
        let text = "diff --git a/img.png b/img.png\nBinary files a/img.png and b/img.png differ\n";
        let files = parse_unified_diff(text);
        assert_eq!(files.len(), 1);
        assert!(files[0].binary);
        assert_eq!(files[0].hunks[0].lines[0].tag, DiffTag::Binary);
    }

    #[test]
    fn handles_empty_input() {
        assert!(parse_unified_diff("").is_empty());
    }
}
