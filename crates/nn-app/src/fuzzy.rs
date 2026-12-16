//! 轻量模糊匹配：用于命令面板 / 跳转符号的过滤与排序。
//!
//! 采用「子序列 + 打分」：needle 的字符需按顺序出现在 haystack 中（大小写不敏感），
//! 连续命中、词首命中、前缀命中得分更高，haystack 越长略微扣分。返回 `None` 表示不匹配。
//! 相比 `contains` 子串匹配，支持「如 `gtl` 命中 `Go to line`」这类缩写输入。

/// 词边界字符（命中这些字符之后的字符算作词首）。
fn is_boundary(c: char) -> bool {
    c.is_whitespace() || matches!(c, '/' | '\\' | '.' | '_' | '-' | ':' | '>' | '(' | '[')
}

/// 大小写不敏感的单字符相等。
fn eq_ignore_case(a: char, b: char) -> bool {
    a.to_lowercase().eq(b.to_lowercase())
}

/// 计算 `needle` 对 `haystack` 的模糊匹配得分；不匹配返回 `None`。
pub(crate) fn fuzzy_score(haystack: &str, needle: &str) -> Option<i32> {
    let needle = needle.trim();
    if needle.is_empty() {
        return Some(0);
    }
    let hay: Vec<char> = haystack.chars().collect();
    let pat: Vec<char> = needle.chars().collect();
    let mut score = 0i32;
    let mut cursor = 0usize;
    let mut prev_match: Option<usize> = None;
    for &want in &pat {
        let mut found = None;
        while cursor < hay.len() {
            if eq_ignore_case(hay[cursor], want) {
                found = Some(cursor);
                break;
            }
            cursor += 1;
        }
        let Some(index) = found else {
            return None; // 有字符没匹配上
        };
        score += 10;
        if index == 0 {
            score += 12; // 前缀命中
        } else if is_boundary(hay[index - 1]) {
            score += 18; // 词首命中
        }
        if prev_match == Some(index.wrapping_sub(1)) && index > 0 {
            score += 14; // 连续命中
        }
        prev_match = Some(index);
        cursor = index + 1;
    }
    // 越短的标签越优先（避免长描述压倒精确短命令）。
    score -= hay.len() as i32 / 4;
    Some(score)
}

#[cfg(test)]
mod tests {
    use super::fuzzy_score;

    #[test]
    fn empty_needle_matches_everything() {
        assert_eq!(fuzzy_score("anything", ""), Some(0));
        assert_eq!(fuzzy_score("anything", "   "), Some(0));
    }

    #[test]
    fn subsequence_matches_case_insensitively() {
        assert!(fuzzy_score("Go to line", "gtl").is_some());
        assert!(fuzzy_score("Go to line", "GTL").is_some());
        assert!(fuzzy_score("Toggle Comment", "tglc").is_some());
    }

    #[test]
    fn out_of_order_or_missing_char_does_not_match() {
        assert_eq!(fuzzy_score("abc", "acb"), None);
        assert_eq!(fuzzy_score("abc", "abcd"), None);
    }

    #[test]
    fn prefix_and_boundary_rank_higher() {
        let prefix = fuzzy_score("Goto line", "go").unwrap();
        let scattered = fuzzy_score("Group output", "go").unwrap();
        assert!(prefix > scattered, "前缀命中应比分散命中得分高");
    }

    #[test]
    fn shorter_label_wins_all_else_equal() {
        let short = fuzzy_score("sort", "sort").unwrap();
        let long = fuzzy_score("sort lines ascending", "sort").unwrap();
        assert!(short > long, "更短的标签应更靠前");
    }
}
