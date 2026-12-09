//! 解析 `git log --format=...` 的记录流。
//!
//! 命令构造见 [`crate::command::argv_log`]：
//! `--format=%H%x1f%h%x1f%an%x1f%ae%x1f%aI%x1f%s%x1f%D%x1e --numstat`，
//! 记录以 `\x1e` 分隔、字段以 `\x1f` 分隔，同一记录尾部跟该提交每个文件的
//! `added<TAB>removed<TAB>path`（numstat）行。

use crate::error::GitError;
use crate::model::LogEntry;

/// 解析 log 记录流（含 numstat 行与 refs 装饰）。
pub fn parse_log(output: &[u8]) -> Result<Vec<LogEntry>, GitError> {
    let text = String::from_utf8_lossy(output);
    let mut entries = Vec::new();
    let mut pending: Option<LogEntry> = None;

    for raw in text.lines() {
        let line = raw.trim_end_matches(['\n', '\r', '\x1e']);
        if line.contains('\x1f') {
            if let Some(entry) = pending.take() {
                entries.push(entry);
            }
            let mut fields = line.split('\x1f');
            let (
                Some(id),
                Some(short),
                Some(author),
                Some(email),
                Some(date),
                Some(subject),
                Some(refs_raw),
            ) = (
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
            )
            else {
                return Err(GitError::ParseFailed {
                    context: "log 记录字段不足 7 个".into(),
                });
            };
            pending = Some(LogEntry {
                id: id.to_string(),
                short_id: short.to_string(),
                author_name: author.to_string(),
                author_email: email.to_string(),
                author_date_iso: date.to_string(),
                subject: subject.to_string(),
                refs: refs_raw
                    .split(',')
                    .map(str::trim)
                    .filter(|r| !r.is_empty())
                    .map(str::to_string)
                    .collect(),
                added: 0,
                removed: 0,
            });
        } else if let Some(entry) = pending.as_mut() {
            if !line.contains('\t') {
                continue;
            }
            let mut parts = line.splitn(3, '\t');
            let Some(added_s) = parts.next() else {
                continue;
            };
            let Some(removed_s) = parts.next() else {
                continue;
            };
            if let Ok(n) = added_s.trim().parse::<u32>() {
                entry.added += n;
            }
            if let Ok(n) = removed_s.trim().parse::<u32>() {
                entry.removed += n;
            }
        }
    }
    if let Some(entry) = pending.take() {
        entries.push(entry);
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_records_with_numstat_and_refs() {
        let out = concat!(
            "0000000000000000000000000000000000000000\x1f1111111\x1f张三\x1fzhang@example.com\x1f2026-12-08T10:00:00+08:00\x1f首次提交\x1fHEAD -> main\x1e\n",
            "1\t2\tsrc/a.rs\n",
            "0000000000000000000000000000000000000001\x1f2222222\x1f李四\x1fli@example.com\x1f2026-12-08T11:30:00+08:00\x1f修复解析\x1ftag: v1\x1e\n",
            "-\t-\timg.png\n",
        );
        let entries = parse_log(out.as_bytes()).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].author_email, "zhang@example.com");
        assert_eq!(entries[0].refs, vec!["HEAD -> main".to_string()]);
        assert_eq!((entries[0].added, entries[0].removed), (1, 2));
        assert_eq!(entries[1].refs, vec!["tag: v1".to_string()]);
        assert_eq!(
            (entries[1].added, entries[1].removed),
            (0, 0),
            "二进制不计行数"
        );
    }

    #[test]
    fn empty_output_is_empty() {
        assert!(parse_log(b"").unwrap().is_empty());
    }

    #[test]
    fn malformed_record_errors() {
        let err = parse_log("abc\x1fdef".as_bytes()).unwrap_err();
        assert!(matches!(err, GitError::ParseFailed { .. }));
    }
}
