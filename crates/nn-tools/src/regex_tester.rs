//! 正则测试器：匹配、捕获组、行定位（基于 `regex` crate）。

use regex::Regex;
use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MatchInfo {
    /// 整个匹配的文本。
    pub text: String,
    /// 匹配在输入里的字节范围。
    pub range: Range<usize>,
    /// 捕获组（下标 0 是整个匹配，与 regex 一致；未参与匹配的组为 None）。
    pub groups: Vec<Option<String>>,
    /// 匹配首字节所在行（0 起）与列（0 起字符列）。
    pub line: usize,
    pub column: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RegexReport {
    /// 编译错误（None = 编译成功）。
    pub error: Option<String>,
    /// 所有匹配（按出现顺序）。
    pub matches: Vec<MatchInfo>,
}

/// 测试正则。大小写不敏感（`(?i)`）等内联标志由用户写在模式里。
pub fn test_regex(pattern: &str, input: &str) -> RegexReport {
    let re = match Regex::new(pattern) {
        Ok(re) => re,
        Err(err) => {
            return RegexReport {
                error: Some(err.to_string()),
                matches: Vec::new(),
            };
        }
    };
    let matches = re
        .captures_iter(input)
        .filter_map(|caps| {
            let whole = caps.get(0)?;
            let groups: Vec<Option<String>> = (0..caps.len())
                .map(|i| caps.get(i).map(|m| m.as_str().to_string()))
                .collect();
            let (line, column) = line_col_of(input, whole.start());
            Some(MatchInfo {
                text: whole.as_str().to_string(),
                range: whole.range(),
                groups,
                line,
                column,
            })
        })
        .collect();
    RegexReport {
        error: None,
        matches,
    }
}

/// 匹配（替换高亮用）：所有匹配的字节区间。
pub fn match_ranges(pattern: &str, input: &str) -> Result<Vec<Range<usize>>, String> {
    let re = Regex::new(pattern).map_err(|err| err.to_string())?;
    Ok(re.find_iter(input).map(|m| m.range()).collect())
}

fn line_col_of(input: &str, offset: usize) -> (usize, usize) {
    let prefix = &input[..offset.min(input.len())];
    let line = prefix.matches('\n').count();
    let last_line_start = prefix.rfind('\n').map(|i| i + 1).unwrap_or(0);
    let column = prefix[last_line_start..].chars().count();
    (line, column)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_matches_with_groups_and_positions() {
        let report = test_regex(r"(\w+)@(\w+)", "发件人 a@b 与 c@d 收");
        assert!(report.error.is_none());
        assert_eq!(report.matches.len(), 2);
        let first = &report.matches[0];
        assert_eq!(first.text, "a@b");
        assert_eq!(first.groups[1].as_deref(), Some("a"));
        assert_eq!(first.groups[2].as_deref(), Some("b"));
        assert_eq!(first.line, 0);
        assert_eq!(first.column, 4, "字符列（中文占 1 列）");
        let second = &report.matches[1];
        assert_eq!(second.text, "c@d");
        assert_eq!(second.column, 10);
    }

    #[test]
    fn invalid_pattern_reports_error() {
        let report = test_regex("(unclosed", "abc");
        assert!(report.error.is_some());
        assert!(report.matches.is_empty());
    }

    #[test]
    fn optional_groups_stay_none() {
        let report = test_regex(r"(a)(x)?", "a");
        assert_eq!(report.matches.len(), 1);
        assert_eq!(report.matches[0].groups[1], Some("a".to_string()));
        assert_eq!(report.matches[0].groups[2], None);
    }

    #[test]
    fn multi_line_positions() {
        let report = test_regex("x", "ab\nx\nx");
        assert_eq!(report.matches.len(), 2);
        assert_eq!((report.matches[0].line, report.matches[0].column), (1, 0));
        assert_eq!((report.matches[1].line, report.matches[1].column), (2, 0));
    }

    #[test]
    fn inline_flags_respected() {
        let report = test_regex("(?i)abc", "ABC");
        assert_eq!(report.matches.len(), 1);
    }

    #[test]
    fn match_ranges_for_highlight() {
        let ranges = match_ranges("b", "abcb").unwrap();
        assert_eq!(ranges, vec![1..2, 3..4]);
        assert!(match_ranges("[", "x").is_err());
    }
}
