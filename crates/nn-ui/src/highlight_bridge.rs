//! 代码语法高亮桥接（syntect → GPUI `TextRun`）与真斜体字体回退。
//!
//! syntect 走纯 Rust fancy-regex 后端（`default-fancy` feature），语法集与
//! 主题集经 `OnceLock` 全局缓存，进程内只加载一次。
//!
//! 斜体回退部分解决的是 CJK 混排的通用难题：GPUI Linux 不会为缺斜体字重
//! 的字体合成伪斜体，而 Noto Sans CJK SC 等基础字体恰恰没有真斜体字面。
//! 这里按西文 / CJK / 等宽三类分别挑选具备真斜体的回退字体族，并以
//! `(body_font, mono_font)` 为键做线程局部缓存，未来非代码 run 的斜体
//! 渲染同样复用这套机制。

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

use gpui::{FontStyle, FontWeight, StrikethroughStyle, TextRun, UnderlineStyle, Window, px, rgb};

use crate::theme::Theme;

// ---------------------------------------------------------------------------
// syntect 全局集合与语法选择
// ---------------------------------------------------------------------------

static SYNTAX_SET: OnceLock<syntect::parsing::SyntaxSet> = OnceLock::new();
static THEME_SET: OnceLock<syntect::highlighting::ThemeSet> = OnceLock::new();

pub fn syntax_set() -> &'static syntect::parsing::SyntaxSet {
    SYNTAX_SET.get_or_init(syntect::parsing::SyntaxSet::load_defaults_newlines)
}

pub fn theme_set() -> &'static syntect::highlighting::ThemeSet {
    THEME_SET.get_or_init(syntect::highlighting::ThemeSet::load_defaults)
}

/// 为代码块选择语法（按语言 token；未知回退纯文本）。
pub fn code_syntax(info: Option<&str>) -> &'static syntect::parsing::SyntaxReference {
    let ss = syntax_set();
    info.and_then(|lang| ss.find_syntax_by_token(lang))
        .unwrap_or_else(|| ss.find_syntax_plain_text())
}

/// 亮暗主题对应的 syntect 主题名。
pub fn syntect_theme_name(dark: bool) -> &'static str {
    if dark {
        "base16-ocean.dark"
    } else {
        "base16-ocean.light"
    }
}

/// 代码块内一行的文本 run（syntect 样式 → gpui TextRun）。
///
/// 与 nextmd 的通用路径不同，这里直接每个样式跨度 push 单个 run：
/// 通用辅助函数在 `is_code=true` 分支里实际只做"等宽族替换后整段单
/// run"，并不按 CJK/拉丁脚本切分——等宽字体族（如 Maple Mono NF CN）
/// 自身即覆盖 CJK 注释字形，因此桥内联完成该替换即可，无需经过通用
/// 函数的多参数调用。
pub fn code_line_runs(
    highlighter: &mut syntect::easy::HighlightLines,
    line: &str,
    theme: &Theme,
    mono_font: &str,
) -> Vec<TextRun> {
    let mut runs = Vec::new();
    if let Ok(style_spans) = highlighter.highlight_line(line, syntax_set()) {
        let mono = gpui::font(mono_font.to_string());
        let fallback = cached_italic_fallback_for_family(mono_font);
        for (style, text) in style_spans {
            if text.is_empty() {
                continue;
            }
            let fg = style.foreground;
            let mut font = mono.clone();
            if style
                .font_style
                .contains(syntect::highlighting::FontStyle::BOLD)
            {
                font.weight = FontWeight(700.);
            }
            if style
                .font_style
                .contains(syntect::highlighting::FontStyle::ITALIC)
            {
                font.style = FontStyle::Italic;
                // 整段替换为具备真斜体的等宽族（代码路径不切分脚本）
                if let Some(fb) = &fallback
                    && font.family.as_ref() != fb.mono_family
                {
                    font.family = fb.mono_family.clone().into();
                }
            }
            let hex = u32::from(fg.r) << 16 | u32::from(fg.g) << 8 | u32::from(fg.b);
            runs.push(TextRun {
                len: text.len(),
                font,
                color: rgb(hex).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            });
        }
    }
    if runs.is_empty() && !line.is_empty() {
        // 高亮失败时整行以成功色兜底，避免空白闪烁
        runs.push(TextRun {
            len: line.len(),
            font: gpui::font(mono_font.to_string()),
            color: rgb(theme.green).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    runs
}

// ---------------------------------------------------------------------------
// 真斜体字体回退（CJK 混排通用难题）
// ---------------------------------------------------------------------------

/// 当基础字体缺少真斜体字重（如 Noto Sans CJK SC）时，为西文、CJK 与等宽代码
/// 分别记录具备真斜体的回退字体族；GPUI Linux 不会对缺斜体字体合成伪斜体。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItalicFontFallback {
    pub latin_family: String,
    pub cjk_family: String,
    pub mono_family: String,
}

thread_local! {
    static ITALIC_FONT_CACHE: RefCell<HashMap<(String, String), ItalicFontFallback>> =
        RefCell::new(HashMap::new());
}

fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x2E80..=0x303F
            | 0x3040..=0x31BF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFF00..=0xFFEF
            | 0x20000..=0x323AF
    )
}

/// 按候选优先级挑选真斜体回退字体；`has_italic(family, require_cjk)` 判定字重与字形覆盖。
pub fn pick_italic_fallback_with_probe<F>(
    body_font: &str,
    mono_font: &str,
    mut has_italic: F,
) -> ItalicFontFallback
where
    F: FnMut(&str, bool) -> bool,
{
    let is_serif = body_font.contains("Serif") || body_font.contains("Song");
    let latin_candidates_sans = [
        body_font,
        "Noto Sans",
        "Inter",
        "Liberation Sans",
        "DejaVu Sans",
        "IBM Plex Sans",
        "Ubuntu",
        "Roboto",
        "Cantarell",
        "Arial",
        "Helvetica",
        mono_font,
        "Maple Mono NF CN",
        "Maple Mono Normal NF CN",
    ];
    let latin_candidates_serif = [
        body_font,
        "Noto Serif",
        "Liberation Serif",
        "DejaVu Serif",
        "Times New Roman",
        "Georgia",
        "Noto Sans",
        mono_font,
        "Maple Mono NF CN",
    ];
    let latin_list: &[&str] = if is_serif {
        &latin_candidates_serif
    } else {
        &latin_candidates_sans
    };
    let latin_family = latin_list
        .iter()
        .copied()
        .find(|f| has_italic(f, false))
        .unwrap_or(body_font)
        .to_string();

    let cjk_candidates = [
        body_font,
        mono_font,
        "Maple Mono NF CN",
        "Maple Mono Normal NF CN",
        "LXGW WenKai Mono",
        "Noto Sans Mono CJK SC",
    ];
    let cjk_family = cjk_candidates
        .iter()
        .copied()
        .find(|f| has_italic(f, true))
        .unwrap_or(body_font)
        .to_string();

    let mono_candidates = [
        mono_font,
        "Maple Mono NF CN",
        "Maple Mono Normal NF CN",
        "JetBrains Mono",
        "Fira Code",
        "DejaVu Sans Mono",
        "Noto Sans Mono CJK SC",
    ];
    let mono_family = mono_candidates
        .iter()
        .copied()
        .find(|f| has_italic(f, false))
        .unwrap_or(mono_font)
        .to_string();

    ItalicFontFallback {
        latin_family,
        cjk_family,
        mono_family,
    }
}

/// 解析并缓存 `(body_font, mono_font)` 对应的真斜体字体回退方案（每组配置只查询一次 TextSystem）。
pub fn ensure_italic_fallback(
    window: &Window,
    body_font: &str,
    mono_font: &str,
) -> ItalicFontFallback {
    let key = (body_font.to_string(), mono_font.to_string());
    if let Some(hit) = ITALIC_FONT_CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return hit;
    }
    let ts = window.text_system();
    let all_names = ts.all_font_names();
    let resolved = pick_italic_fallback_with_probe(body_font, mono_font, |family, require_cjk| {
        if all_names
            .binary_search_by(|name| name.as_str().cmp(family))
            .is_err()
        {
            return false;
        }
        let normal = gpui::font(family.to_string());
        let mut italic = normal.clone();
        italic.style = FontStyle::Italic;
        let normal_id = ts.resolve_font(&normal);
        let italic_id = ts.resolve_font(&italic);
        if normal_id == italic_id {
            return false;
        }
        let probe = if require_cjk { '中' } else { 'a' };
        ts.typographic_bounds(italic_id, px(16.), probe).is_ok()
    });
    ITALIC_FONT_CACHE.with(|c| {
        c.borrow_mut().insert(key, resolved.clone());
    });
    resolved
}

/// 只读查询已缓存的回退方案（按 `(body_font, mono_font)` 精确匹配）。
pub fn cached_italic_fallback(body_font: &str, mono_font: &str) -> Option<ItalicFontFallback> {
    ITALIC_FONT_CACHE.with(|c| {
        c.borrow()
            .iter()
            .find(|((b, m), _)| b == body_font && m == mono_font)
            .map(|(_, v)| v.clone())
    })
}

/// 按字体族模糊查询已缓存的回退方案（先匹配 body_font 再匹配 mono_font）。
pub fn cached_italic_fallback_for_family(family: &str) -> Option<ItalicFontFallback> {
    ITALIC_FONT_CACHE.with(|c| {
        let map = c.borrow();
        map.iter()
            .find(|((b, _), _)| b == family)
            .or_else(|| map.iter().find(|((_, m), _)| m == family))
            .map(|(_, v)| v.clone())
    })
}

/// 将一段同样式文本拆分为一个或多个 `TextRun`；当处于斜体样式且启用了字体回退时，
/// 沿 CJK / 非 CJK 脚本边界拆分，确保拉丁字母与中文各自命中真斜体字面。
#[allow(clippy::too_many_arguments)]
pub fn push_runs_with_italic_fallback(
    out: &mut Vec<TextRun>,
    segment: &str,
    mut font: gpui::Font,
    color: gpui::Hsla,
    background_color: Option<gpui::Hsla>,
    underline: Option<UnderlineStyle>,
    strikethrough: Option<StrikethroughStyle>,
    is_code: bool,
    fallback: Option<&ItalicFontFallback>,
) {
    if segment.is_empty() {
        return;
    }
    if font.style != FontStyle::Italic {
        out.push(TextRun {
            len: segment.len(),
            font,
            color,
            background_color,
            underline,
            strikethrough,
        });
        return;
    }
    let Some(fb) = fallback else {
        out.push(TextRun {
            len: segment.len(),
            font,
            color,
            background_color,
            underline,
            strikethrough,
        });
        return;
    };
    if is_code {
        if font.family.as_ref() != fb.mono_family {
            font.family = fb.mono_family.clone().into();
        }
        out.push(TextRun {
            len: segment.len(),
            font,
            color,
            background_color,
            underline,
            strikethrough,
        });
        return;
    }
    if fb.latin_family == fb.cjk_family {
        if font.family.as_ref() != fb.latin_family {
            font.family = fb.latin_family.clone().into();
        }
        out.push(TextRun {
            len: segment.len(),
            font,
            color,
            background_color,
            underline,
            strikethrough,
        });
        return;
    }

    let mut run_start = 0usize;
    let mut cur_cjk: Option<bool> = None;
    for (idx, ch) in segment.char_indices() {
        let cjk = is_cjk_char(ch);
        match cur_cjk {
            Some(prev) if prev != cjk => {
                let mut part_font = font.clone();
                part_font.family = if prev {
                    fb.cjk_family.clone().into()
                } else {
                    fb.latin_family.clone().into()
                };
                out.push(TextRun {
                    len: idx - run_start,
                    font: part_font,
                    color,
                    background_color,
                    underline,
                    strikethrough,
                });
                run_start = idx;
                cur_cjk = Some(cjk);
            }
            None => cur_cjk = Some(cjk),
            _ => {}
        }
    }
    if run_start < segment.len() {
        let mut part_font = font;
        part_font.family = if cur_cjk.unwrap_or(false) {
            fb.cjk_family.clone().into()
        } else {
            fb.latin_family.clone().into()
        };
        out.push(TextRun {
            len: segment.len() - run_start,
            font: part_font,
            color,
            background_color,
            underline,
            strikethrough,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_syntax_selects_by_token_and_falls_back_to_plain() {
        assert_eq!(code_syntax(Some("rust")).name, "Rust");
        assert_eq!(code_syntax(Some("py")).name, "Python");
        // 未知 token / 无 token 一律回退纯文本
        let plain = syntax_set().find_syntax_plain_text().name.clone();
        assert_eq!(code_syntax(Some("不存在的语言")).name, plain);
        assert_eq!(code_syntax(None).name, plain);
    }

    #[test]
    fn syntect_theme_name_resolves_for_both_families() {
        assert_eq!(syntect_theme_name(true), "base16-ocean.dark");
        assert_eq!(syntect_theme_name(false), "base16-ocean.light");
        // 内置主题集合确实带这两个主题
        assert!(theme_set().themes.contains_key(syntect_theme_name(true)));
        assert!(theme_set().themes.contains_key(syntect_theme_name(false)));
    }

    #[test]
    fn code_line_runs_cover_whole_line_and_skip_empty_line() {
        let theme = crate::theme::theme_for_mode(
            crate::theme::ThemeMode::Dark,
            gpui::WindowAppearance::Dark,
        );
        let mut hl = syntect::easy::HighlightLines::new(
            code_syntax(Some("rust")),
            &theme_set().themes[syntect_theme_name(true)],
        );
        let line = "let x = 1;\n";
        let runs = code_line_runs(&mut hl, line, &theme, "Maple Mono NF CN");
        assert!(!runs.is_empty());
        assert!(runs.iter().all(|r| r.len > 0));
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), line.len());

        // 空行不产生任何 run
        let runs = code_line_runs(&mut hl, "", &theme, "Maple Mono NF CN");
        assert!(runs.is_empty());
    }

    #[test]
    fn pick_italic_fallback_resolves_cjk_and_serif_fonts() {
        let fb = pick_italic_fallback_with_probe(
            "Noto Sans CJK SC",
            "Maple Mono NF CN",
            |family, require_cjk| {
                matches!(
                    (family, require_cjk),
                    ("Noto Sans", false) | ("Maple Mono NF CN", _)
                )
            },
        );
        assert_eq!(fb.latin_family, "Noto Sans");
        assert_eq!(fb.cjk_family, "Maple Mono NF CN");
        assert_eq!(fb.mono_family, "Maple Mono NF CN");

        let serif_fb = pick_italic_fallback_with_probe(
            "Noto Serif CJK SC",
            "Maple Mono NF CN",
            |family, require_cjk| {
                matches!(
                    (family, require_cjk),
                    ("Noto Serif", false) | ("Noto Sans", false) | ("Maple Mono NF CN", _)
                )
            },
        );
        assert_eq!(serif_fb.latin_family, "Noto Serif");
        assert_eq!(serif_fb.cjk_family, "Maple Mono NF CN");

        let native_fb =
            pick_italic_fallback_with_probe("Maple Mono NF CN", "Maple Mono NF CN", |family, _| {
                family == "Maple Mono NF CN"
            });
        assert_eq!(native_fb.latin_family, "Maple Mono NF CN");
        assert_eq!(native_fb.cjk_family, "Maple Mono NF CN");
    }

    #[test]
    fn code_italic_run_substitutes_mono_family_in_single_run() {
        // is_code=true：不做脚本切分，整段替换为等宽斜体族的单 run
        let fb = ItalicFontFallback {
            latin_family: "Noto Sans".into(),
            cjk_family: "Maple Mono NF CN".into(),
            mono_family: "Maple Mono NF CN".into(),
        };
        let mut font = gpui::font("Noto Sans Mono CJK SC");
        font.style = FontStyle::Italic;
        let mut runs = Vec::new();
        push_runs_with_italic_fallback(
            &mut runs,
            "code 中文",
            font,
            rgb(0x000000).into(),
            None,
            None,
            None,
            true,
            Some(&fb),
        );
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].len, "code 中文".len());
        assert_eq!(runs[0].font.family.as_ref(), "Maple Mono NF CN");
        assert_eq!(runs[0].font.style, FontStyle::Italic);
    }

    #[test]
    fn push_runs_with_italic_fallback_splits_latin_and_cjk_cleanly() {
        let theme = crate::theme::theme_for_mode(
            crate::theme::ThemeMode::Light,
            gpui::WindowAppearance::Light,
        );
        let fb = ItalicFontFallback {
            latin_family: "Noto Sans".into(),
            cjk_family: "Maple Mono NF CN".into(),
            mono_family: "Maple Mono NF CN".into(),
        };
        let mut font = gpui::font("Noto Sans CJK SC");
        font.weight = FontWeight(700.);
        font.style = FontStyle::Italic;

        let text = "Hello 世界!";
        let mut runs = Vec::new();
        push_runs_with_italic_fallback(
            &mut runs,
            text,
            font,
            rgb(theme.fg).into(),
            None,
            None,
            None,
            false,
            Some(&fb),
        );
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[0].len, "Hello ".len());
        assert_eq!(runs[0].font.family.as_ref(), "Noto Sans");
        assert_eq!(runs[0].font.style, FontStyle::Italic);
        assert_eq!(runs[0].font.weight, FontWeight(700.));

        assert_eq!(runs[1].len, "世界".len());
        assert_eq!(runs[1].font.family.as_ref(), "Maple Mono NF CN");
        assert_eq!(runs[1].font.style, FontStyle::Italic);
        assert_eq!(runs[1].font.weight, FontWeight(700.));

        assert_eq!(runs[2].len, 1);
        assert_eq!(runs[2].font.family.as_ref(), "Noto Sans");
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), text.len());
    }
}
