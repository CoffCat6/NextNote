//! 解析 `git diff --no-color --no-ext-diff --unified=3` 的 unified 文本。
//!
//! 只负责结构化，不计算 diff（Git 自己算，保证与命令行一致）。
//! 支持多文件 `diff --git` 分组、`@@` hunk、`+/-/空格` 行、二进制提示。

use std::collections::HashMap;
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
                        no_newline: false,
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
    // `\ No newline at end of file`：标记上一行，不新增行。
    if raw.starts_with("\\ ") {
        if let Some(last) = hunk.lines.last_mut() {
            last.no_newline = true;
        }
        return;
    }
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
            no_newline: false,
        }),
        b'-' => hunk.lines.push(DiffLine {
            tag: DiffTag::Delete,
            new_line: None,
            old_line: next_line(hunk, false),
            text,
            no_newline: false,
        }),
        b' ' => hunk.lines.push(DiffLine {
            tag: DiffTag::Equal,
            new_line: next_line(hunk, true),
            old_line: next_line(hunk, false),
            text,
            no_newline: false,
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

/// 从解析结果重建「仅含单个 hunk」的 unified patch，供 `git apply --cached`。
///
/// 保留原 hunk 头与行内容；新旧行数由实际行重算，执行层再加 `--recount` 兜底。
/// 二进制文件 / 空 hunk 返回 None。
pub fn hunk_patch(file: &DiffFile, hunk: &DiffHunk) -> Option<String> {
    if file.binary || hunk.lines.is_empty() {
        return None;
    }
    let old_path = file.old_path.clone().unwrap_or_else(|| file.path.clone());
    let new_path = file.path.clone();
    let old_len = hunk
        .lines
        .iter()
        .filter(|line| line.tag != DiffTag::Insert)
        .count();
    let new_len = hunk
        .lines
        .iter()
        .filter(|line| line.tag != DiffTag::Delete)
        .count();
    let mut patch = String::new();
    patch.push_str(&format!(
        "diff --git a/{} b/{}\n",
        old_path.display(),
        new_path.display()
    ));
    patch.push_str(&format!("--- a/{}\n", old_path.display()));
    patch.push_str(&format!("+++ b/{}\n", new_path.display()));
    patch.push_str(&format!(
        "@@ -{},{} +{},{} @@\n",
        hunk.old_start, old_len, hunk.new_start, new_len
    ));
    for line in &hunk.lines {
        let sign = match line.tag {
            DiffTag::Insert => '+',
            DiffTag::Delete => '-',
            _ => ' ',
        };
        patch.push(sign);
        patch.push_str(&line.text);
        patch.push('\n');
        if line.no_newline {
            patch.push_str("\\ No newline at end of file\n");
        }
    }
    Some(patch)
}

/// 从解析结果重建「仅含某 hunk 内一段连续行（含紧邻上下文）」的 unified patch。
///
/// 用于「暂存所选行」：`start..=end` 为 hunk 内行索引，自动补上一行上下文
/// 便于 `git apply` 定位；若所选区间不含任何 +/- 行则返回 None（无内容可暂存）。
pub fn lines_patch(file: &DiffFile, hunk: &DiffHunk, start: usize, end: usize) -> Option<String> {
    if file.binary || hunk.lines.is_empty() || start > end || end >= hunk.lines.len() {
        return None;
    }
    let mut include: Vec<usize> = Vec::new();
    if start > 0 {
        include.push(start - 1); // 前一行上下文
    }
    include.extend(start..=end);
    if end + 1 < hunk.lines.len() {
        include.push(end + 1); // 后一行上下文
    }
    if !include
        .iter()
        .any(|&i| hunk.lines[i].tag == DiffTag::Insert || hunk.lines[i].tag == DiffTag::Delete)
    {
        return None;
    }
    let old_path = file.old_path.clone().unwrap_or_else(|| file.path.clone());
    let new_path = file.path.clone();
    // 起始行号：第一个有 old/new 行号的所选行（上下文与删除给 old，新增给 new）。
    let mut old_start = 0usize;
    let mut new_start = 0usize;
    for &i in &include {
        if old_start == 0 && (hunk.lines[i].tag != DiffTag::Insert) {
            old_start = hunk.lines[i].old_line.unwrap_or(1);
        }
        if new_start == 0 && (hunk.lines[i].tag != DiffTag::Delete) {
            new_start = hunk.lines[i].new_line.unwrap_or(1);
        }
    }
    let old_len = include
        .iter()
        .filter(|&&i| hunk.lines[i].tag != DiffTag::Insert)
        .count();
    let new_len = include
        .iter()
        .filter(|&&i| hunk.lines[i].tag != DiffTag::Delete)
        .count();
    let mut patch = String::new();
    patch.push_str(&format!(
        "diff --git a/{} b/{}\n--- a/{}\n+++ b/{}\n@@ -{},{} +{},{} @@\n",
        old_path.display(),
        new_path.display(),
        old_path.display(),
        new_path.display(),
        old_start,
        old_len,
        new_start,
        new_len
    ));
    for &i in &include {
        let line = &hunk.lines[i];
        let sign = match line.tag {
            DiffTag::Insert => '+',
            DiffTag::Delete => '-',
            _ => ' ',
        };
        patch.push(sign);
        patch.push_str(&line.text);
        patch.push('\n');
        if line.no_newline {
            patch.push_str("\\ No newline at end of file\n");
        }
    }
    Some(patch)
}

/// 输出「新文件行号 → 变更类型」映射（供编辑器 gutter diff 标记消费，GD7 数据契约）。
///
/// - 新增行标记为 `Insert`，行号为该行在新文件中的行号；
/// - 删除行没有新行号，标记到删除发生处的相邻新行（hunk 内最近一个已知新行号）；
/// - 二进制文件不产生逐行标记；rename 时旧路径与新路径都映射同一份标记。
pub fn changed_lines_map(files: &[DiffFile]) -> HashMap<PathBuf, Vec<(usize, DiffTag)>> {
    let mut map: HashMap<PathBuf, Vec<(usize, DiffTag)>> = HashMap::new();
    for file in files {
        if file.binary {
            continue;
        }
        let mut marks: Vec<(usize, DiffTag)> = Vec::new();
        for hunk in &file.hunks {
            let mut last_new = hunk.new_start.max(1);
            for line in &hunk.lines {
                match line.tag {
                    DiffTag::Insert => {
                        if let Some(n) = line.new_line {
                            marks.push((n, DiffTag::Insert));
                            last_new = n;
                        }
                    }
                    DiffTag::Delete => marks.push((last_new, DiffTag::Delete)),
                    DiffTag::Equal => {
                        if let Some(n) = line.new_line {
                            last_new = n;
                        }
                    }
                    DiffTag::Binary => {}
                }
            }
        }
        marks.sort_by_key(|(line, _)| *line);
        marks.dedup();
        map.insert(file.path.clone(), marks.clone());
        if let Some(old) = &file.old_path {
            map.insert(old.clone(), marks);
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_lines_map_maps_rename_both_paths() {
        let file = DiffFile {
            path: PathBuf::from("new.rs"),
            old_path: Some(PathBuf::from("old.rs")),
            binary: false,
            hunks: vec![DiffHunk {
                old_start: 1,
                new_start: 1,
                lines: vec![DiffLine {
                    tag: DiffTag::Insert,
                    new_line: Some(1),
                    old_line: None,
                    text: "x".to_string(),
                    no_newline: false,
                }],
            }],
        };
        let map = changed_lines_map(&[file]);
        assert_eq!(map.get(&PathBuf::from("new.rs")).map(Vec::len), Some(1));
        assert_eq!(map.get(&PathBuf::from("old.rs")).map(Vec::len), Some(1));
    }

    #[test]
    fn changed_lines_map_marks_modified_line() {
        let text = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,3 @@\n line1\n-old\n+new\n line3\n";
        let files = parse_unified_diff(text);
        let map = changed_lines_map(&files);
        let marks = map.get(&PathBuf::from("a.txt")).expect("a.txt 应有标记");
        assert!(marks.iter().any(|(_, tag)| *tag == DiffTag::Insert));
        assert!(marks.iter().any(|(_, tag)| *tag == DiffTag::Delete));
    }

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

    #[test]
    fn builds_single_hunk_patch() {
        let text =
            "diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -1,2 +1,3 @@\n a\n-b\n+c\n+d\n";
        let files = parse_unified_diff(text);
        let patch = hunk_patch(&files[0], &files[0].hunks[0]).expect("patch");
        assert!(patch.starts_with("diff --git a/x.rs b/x.rs\n"));
        assert!(patch.contains("--- a/x.rs"));
        assert!(patch.contains("+++ b/x.rs"));
        // old = 上下文 + 删除 = 2；new = 上下文 + 新增 = 3。
        assert!(patch.contains("@@ -1,2 +1,3 @@"), "patch={patch}");
        assert!(patch.contains("\n-b\n"));
        assert!(patch.contains("\n+c\n"));
    }

    #[test]
    fn builds_lines_patch_with_adjacent_context() {
        // 5 行：ctx, ins, ctx, del, ctx；选 1..=1（仅新增行）。
        let text = "\
diff --git a/f.txt b/f.txt
--- a/f.txt
+++ b/f.txt
@@ -1,5 +1,6 @@
 ctx0
+new
 ctx2
-old
 ctx4
";
        let files = parse_unified_diff(text);
        let hunk = &files[0].hunks[0];
        // 选第 1 行（新增行，line_index=1），应带上下文 ctx0 / ctx2。
        let patch = lines_patch(&files[0], hunk, 1, 1).expect("lines patch");
        assert!(patch.contains("@@ -1,2 +1,3 @@"), "patch={patch}");
        assert!(patch.contains("\n ctx0\n"));
        assert!(patch.contains("\n+new\n"));
        assert!(patch.contains("\n ctx2\n"));
    }

    #[test]
    fn preserves_no_newline_marker_in_patch() {
        let text = "\
diff --git a/f.txt b/f.txt
--- a/f.txt
+++ b/f.txt
@@ -1 +1 @@
-old
+new
\\ No newline at end of file
";
        let files = parse_unified_diff(text);
        assert!(files[0].hunks[0].lines[1].no_newline);
        let patch = hunk_patch(&files[0], &files[0].hunks[0]).expect("patch");
        assert!(patch.contains("\\ No newline at end of file\n"));
    }
}
