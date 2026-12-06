//! 导出为 HTML：复用 syntect 高亮，输出带内联样式的自包含页面（可选行号）。
//!
//! 纯逻辑（不依赖窗口），可 headless 测试；菜单「文件 → 导出为 HTML…」调用。

use syntect::easy::HighlightLines;
use syntect::highlighting::FontStyle;
use syntect::util::LinesWithEndings;

use crate::highlight_bridge::{code_syntax, syntax_set, syntect_theme_name, theme_set};
use crate::theme::Theme;

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn hex(color: u32) -> String {
    format!("#{:06x}", color & 0x00ff_ffff)
}

/// 把文档导出为自包含 HTML。`language_token` 用于选语法（None / 未知 → 纯文本）。
pub fn export_html(
    text: &str,
    language_token: Option<&str>,
    theme: Theme,
    line_numbers: bool,
) -> String {
    let syntax = code_syntax(language_token);
    let syntect_theme = &theme_set().themes[syntect_theme_name(theme.is_dark())];
    let mut highlighter = HighlightLines::new(syntax, syntect_theme);

    let mut body = String::new();
    for (index, line) in LinesWithEndings::from(text).enumerate() {
        let mut html = String::new();
        if let Ok(spans) = highlighter.highlight_line(line, syntax_set()) {
            for (style, segment) in spans {
                let segment = segment.trim_end_matches(['\n', '\r']);
                if segment.is_empty() {
                    continue;
                }
                let mut css = format!(
                    "color:#{:02x}{:02x}{:02x}",
                    style.foreground.r, style.foreground.g, style.foreground.b
                );
                if style.font_style.contains(FontStyle::ITALIC) {
                    css.push_str(";font-style:italic");
                }
                if style.font_style.contains(FontStyle::BOLD) {
                    css.push_str(";font-weight:600");
                }
                html.push_str(&format!(
                    "<span style=\"{css}\">{}</span>",
                    escape_html(segment)
                ));
            }
        }
        // 空行也占一行高度
        if html.is_empty() {
            html.push_str("&nbsp;");
        }
        if line_numbers {
            body.push_str(&format!(
                "<div class=\"line\"><span class=\"ln\">{}</span><span class=\"tx\">{html}</span></div>\n",
                index + 1
            ));
        } else {
            body.push_str(&format!(
                "<div class=\"line\"><span class=\"tx\">{html}</span></div>\n"
            ));
        }
    }

    let bg = hex(theme.bg);
    let fg = hex(theme.fg);
    let muted = hex(theme.muted);
    format!(
        "<!DOCTYPE html>\n<html lang=\"zh\">\n<head>\n<meta charset=\"utf-8\">\n\
<title>NextNote 导出</title>\n<style>\n\
body {{ margin:0; padding:16px; background:{bg}; color:{fg}; }}\n\
.code {{ font-family: ui-monospace, 'Maple Mono NF CN', 'Noto Sans Mono CJK SC', monospace; \
font-size:13px; line-height:1.55; }}\n\
.line {{ display:flex; white-space:pre; }}\n\
.ln {{ flex:none; width:4em; text-align:right; padding-right:1em; color:{muted}; \
user-select:none; }}\n\
.tx {{ flex:1; min-width:0; }}\n\
</style>\n</head>\n<body>\n<div class=\"code\">\n{body}</div>\n</body>\n</html>\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::theme_for;
    use gpui::WindowAppearance;

    fn test_theme() -> Theme {
        theme_for(WindowAppearance::Dark)
    }

    #[test]
    fn escapes_special_characters() {
        let out = export_html("<a href=\"x\">&'</a>", None, test_theme(), false);
        assert!(out.contains("&lt;a href=&quot;x&quot;&gt;&amp;&#39;&lt;/a&gt;"));
        assert!(!out.contains("<a href=\"x\">"));
    }

    #[test]
    fn renders_line_numbers_and_highlight_spans() {
        let out = export_html("let x = 1;\nfn a() {}\n", Some("rust"), test_theme(), true);
        assert!(out.contains("class=\"ln\">1</span>"));
        assert!(out.contains("class=\"ln\">2</span>"));
        // 有高亮 span（syntect 对 Rust 关键字着色）
        assert!(out.contains("<span style=\"color:#"));
        assert!(out.contains("<!DOCTYPE html>"));
    }
}
