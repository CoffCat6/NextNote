//! 缩进风格检测：从文本内容推断使用的是 Tab 还是空格、以及空格缩进宽度。
//!
//! 打开文件时用一次即可：纯逻辑、无 IO，便于 headless 测试。

/// 从文本推断缩进风格：`Some((宽度, 是否使用空格))`。
///
/// 没有可判断的缩进行时返回 `None`（例如空文档、全平铺无缩进）。
pub fn detect_indentation(text: &str) -> Option<(usize, bool)> {
    let mut tab_lines = 0usize;
    let mut space_indents: Vec<usize> = Vec::new();
    for raw in text.lines() {
        match raw.chars().next() {
            Some('\t') => tab_lines += 1,
            Some(' ') => {
                let n = raw.chars().take_while(|c| *c == ' ').count();
                // 仅统计「有缩进、且缩进之后还有内容」的行（纯空行不参与）
                if n > 0 && raw.chars().nth(n).is_some() {
                    space_indents.push(n);
                }
            }
            _ => {}
        }
    }
    let space_lines = space_indents.len();
    if tab_lines == 0 && space_lines == 0 {
        return None;
    }
    if tab_lines >= space_lines {
        // 以 Tab 缩进为主；宽度仅在显示 Tab 时用，给个默认 4
        Some((4, false))
    } else {
        Some((infer_space_width(&space_indents), true))
    }
}

/// 推断空格缩进宽度：取所有正缩进的最大公约数（夹在 2..=8，无信号默认 4）。
fn infer_space_width(indents: &[usize]) -> usize {
    let mut gcd = 0usize;
    for &n in indents {
        gcd = gcd_two(gcd, n);
    }
    if gcd < 2 { 4 } else { gcd.min(8) }
}

fn gcd_two(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd_two(b, a % b) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_four_space_indent() {
        let text = "fn main() {\n    let x = 1;\n    if x > 0 {\n        x\n    }\n}\n";
        assert_eq!(detect_indentation(text), Some((4, true)));
    }

    #[test]
    fn detects_two_and_three_space_indent() {
        assert_eq!(detect_indentation("a\n  b\n    c\n"), Some((2, true)));
        assert_eq!(detect_indentation("a\n   b\n"), Some((3, true)));
    }

    #[test]
    fn detects_tab_indent() {
        let text = "fn main() {\n\tlet x = 1;\n\tif x > 0 {\n\t\tx\n\t}\n}\n";
        assert_eq!(detect_indentation(text), Some((4, false)));
    }

    #[test]
    fn tab_majority_wins_over_spaces() {
        let text = "\ta\n\tb\n    c\n";
        assert_eq!(detect_indentation(text), Some((4, false)));
    }

    #[test]
    fn no_indentation_returns_none() {
        assert_eq!(detect_indentation(""), None);
        assert_eq!(detect_indentation("a\nb\nc\n"), None);
        // 纯空行（只有空格）不算缩进
        assert_eq!(detect_indentation("a\n   \nb\n"), None);
    }
}
