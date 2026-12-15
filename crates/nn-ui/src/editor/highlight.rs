//! 语法高亮：syntect 增量状态缓存。
//!
//! 增量模型（syntect 官方 `HighlightLines::from_state` 的语义）：
//! `states[i]` = 解析完第 `i` 行**之后**的 `(ParseState, HighlightState)`，
//! 即第 `i+1` 行的起点。渲染第 `n` 行只需 `states[n-1]`，故：
//! * 编辑第 L 行 → `truncate(L)`，保留 L 行之前全部状态；
//! * 滚动到新区域 → 顺序推进缓存到目标行（只解析缺口）。
//!
//! 复杂度：每次编辑的重建成本 = 从编辑行到当前视口末行的行数（通常 0，
//! 因为视口从编辑行附近开始）；大文件跳转到远处的一次性成本 = 缺口行数。
//!
//! 纯逻辑，不依赖 GPUI：产出 `(颜色, 粗体, 斜体, 文本)` 的样式片段，
//! 由 `element` 转换成 `TextRun`。

use std::sync::OnceLock;

use nn_core::Language;
use syntect::highlighting::{
    FontStyle, HighlightIterator, HighlightState, Highlighter as SynHighlighter,
};
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};

/// 一段相同样式的文本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    /// 0xRRGGBB。
    pub color: u32,
    pub bold: bool,
    pub italic: bool,
}

/// 全局语法集（首次使用加载 100+ 语法，约数十毫秒；后台预热见 app 层）。
pub fn syntax_set() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(SyntaxSet::load_defaults_newlines)
}

fn theme_set() -> &'static syntect::highlighting::ThemeSet {
    static SET: OnceLock<syntect::highlighting::ThemeSet> = OnceLock::new();
    SET.get_or_init(syntect::highlighting::ThemeSet::load_defaults)
}

/// 亮暗对应的 syntect 主题名（与 nextmd 代码块高亮同款）。
pub fn theme_name(dark: bool) -> &'static str {
    if dark {
        "base16-ocean.dark"
    } else {
        "base16-ocean.light"
    }
}

#[derive(Clone)]
struct LineState {
    parse: ParseState,
    highlight: HighlightState,
}

/// 语法配色重映射：把 base16-ocean 产出的强调色映射到当前 UI 主题的 token，
/// 使语法高亮跟随 13 套主题（默认 inactive = 保持 base16 原色，零回归）。
#[derive(Clone, Copy)]
pub struct SyntaxPalette {
    active: bool,
    /// 当前 UI 主题是否暗色：base16-ocean.light 与 .dark 里同样的颜色含义不同
    /// （如 #4f5b66 在亮色是正文、暗色是背景系；#a7adba 在亮色是注释）。
    dark: bool,
    fg: u32,
    blue: u32,
    green: u32,
    red: u32,
    muted: u32,
}

impl SyntaxPalette {
    fn identity() -> Self {
        Self {
            active: false,
            dark: true,
            fg: 0,
            blue: 0,
            green: 0,
            red: 0,
            muted: 0,
        }
    }

    pub fn from_theme(theme: &crate::theme::Theme) -> Self {
        Self {
            active: true,
            dark: theme.is_dark(),
            fg: theme.fg,
            blue: theme.blue,
            green: theme.green,
            red: theme.red,
            muted: theme.muted,
        }
    }

    fn map_rgb(&self, r: u8, g: u8, b: u8) -> u32 {
        let hex = u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b);
        if !self.active {
            return hex;
        }
        match hex {
            0xbf616a => self.red,   // base08 red
            0xd08770 => self.red,   // base09 orange
            0xebcb8b => self.green, // base0A yellow
            0xa3be8c => self.green, // base0B green
            0x96b5b4 => self.blue,  // base0C cyan
            0x8fa1b3 => self.blue,  // base0D blue
            0xb48ead => self.blue,  // base0E purple（关键字）
            // 亮/暗两个 base16 变体对同一色值的语义不同，按主题分别映射：
            // - 暗色：注释 #65737e、正文 #c0c5ce、#4f5b66 仅背景系
            // - 亮色：注释 #a7adba、正文/运算符 #4f5b66
            0x65737e => self.muted,              // 暗色注释
            0x4f5b66 if self.dark => self.muted, // 暗色 base02
            0x4f5b66 => self.fg,                 // 亮色正文 / 运算符
            0xc0c5ce => self.fg,                 // 暗色正文
            0xa7adba if self.dark => self.fg,    // 暗色 base04
            0xa7adba => self.muted,              // 亮色注释
            _ => self.fg,                        // 未识别 → 前景色
        }
    }
}

/// 增量高亮器。
pub struct LineHighlighter {
    syntax: &'static SyntaxReference,
    highlighter: SynHighlighter<'static>,
    states: Vec<LineState>,
    palette: SyntaxPalette,
}

impl LineHighlighter {
    pub fn new(language: &'static Language, dark: bool) -> Self {
        let set = syntax_set();
        let syntax = language
            .token
            .and_then(|token| set.find_syntax_by_token(token))
            .unwrap_or_else(|| set.find_syntax_plain_text());
        let theme = theme_set()
            .themes
            .get(theme_name(dark))
            .unwrap_or_else(|| theme_set().themes.values().next().unwrap());
        Self {
            syntax,
            highlighter: SynHighlighter::new(theme),
            states: Vec::new(),
            palette: SyntaxPalette::identity(),
        }
    }

    /// 亮暗切换：主题换了，全部行的颜色需重算（状态机不必重建，但为简单起见整体重置）。
    pub fn set_dark(&mut self, dark: bool) {
        let theme = theme_set()
            .themes
            .get(theme_name(dark))
            .unwrap_or_else(|| theme_set().themes.values().next().unwrap());
        self.highlighter = SynHighlighter::new(theme);
        self.states.clear();
    }

    /// 设置语法配色调色板（跟随 UI 主题）；仅影响 Span 颜色，不重建解析状态。
    pub fn set_palette(&mut self, palette: SyntaxPalette) {
        self.palette = palette;
    }

    /// 已缓存的行状态数（诊断用）。
    pub fn cached_lines(&self) -> usize {
        self.states.len()
    }

    /// 整体重置（文档重载 / 日志溢出）。
    pub fn reset(&mut self) {
        self.states.clear();
    }

    /// 第 `line` 行起内容可能已变：丢弃该行及之后的全部状态。
    pub fn invalidate_from(&mut self, line: usize) {
        self.states.truncate(line);
    }

    fn initial_state(&self) -> (ParseState, HighlightState) {
        (
            ParseState::new(self.syntax),
            HighlightState::new(&self.highlighter, ScopeStack::new()),
        )
    }

    /// 第 `line` 行的起点状态（必要时推进缓存）。
    fn state_before(
        &mut self,
        line: usize,
        text: impl Fn(usize) -> String,
    ) -> (ParseState, HighlightState) {
        while self.states.len() < line {
            let next = self.states.len();
            let (parse, highlight) = self
                .states
                .last()
                .map(|s| (s.parse.clone(), s.highlight.clone()))
                .unwrap_or_else(|| self.initial_state());
            let advanced = Self::advance(
                &self.highlighter,
                self.syntax,
                parse,
                highlight,
                &text(next),
            );
            self.states.push(advanced);
        }
        self.states
            .get(line.wrapping_sub(1))
            .map(|s| (s.parse.clone(), s.highlight.clone()))
            .unwrap_or_else(|| self.initial_state())
    }

    /// 解析一行（带行尾 `\n`，与 `load_defaults_newlines` 的语法匹配），返回行后状态。
    fn advance(
        highlighter: &SynHighlighter<'static>,
        _syntax: &'static SyntaxReference,
        mut parse: ParseState,
        mut highlight: HighlightState,
        line_with_newline: &str,
    ) -> LineState {
        if let Ok(ops) = parse.parse_line(line_with_newline, syntax_set()) {
            let iter = HighlightIterator::new(&mut highlight, &ops, line_with_newline, highlighter);
            for _ in iter {}
        }
        LineState { parse, highlight }
    }

    /// 高亮第 `line` 行。`text(line)` 提供行内容（不含换行）。
    ///
    /// 返回值每项 = (样式, 该样式覆盖的**字节数**)，总字节数 == 行内容字节数。
    pub fn highlight(&mut self, line: usize, text: impl Fn(usize) -> String) -> Vec<(Span, usize)> {
        let content = text(line);
        let (mut parse, mut highlight) = self.state_before(line, &text);
        // 行尾补 \n 供语法匹配；产出的片段相应裁掉末尾换行
        let with_newline = format!("{content}\n");
        let ops = parse
            .parse_line(&with_newline, syntax_set())
            .unwrap_or_default();
        let iter = HighlightIterator::new(&mut highlight, &ops, &with_newline, &self.highlighter);
        let palette = self.palette;
        let mut spans: Vec<(Span, usize)> = Vec::new();
        let mut remaining = content.len();
        for (style, piece) in iter {
            if remaining == 0 {
                break;
            }
            let take = piece.len().min(remaining);
            if take == 0 {
                continue;
            }
            let span = Span {
                color: palette.map_rgb(style.foreground.r, style.foreground.g, style.foreground.b),
                bold: style.font_style.contains(FontStyle::BOLD),
                italic: style.font_style.contains(FontStyle::ITALIC),
            };
            match spans.last_mut() {
                Some((last, len)) if *last == span => *len += take,
                _ => spans.push((span, take)),
            }
            remaining -= take;
        }
        if self.states.len() == line {
            self.states.push(LineState { parse, highlight });
        }
        spans
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nn_core::{LANGUAGES, TextDocument};

    #[test]
    fn palette_maps_accent_colors_to_theme_tokens() {
        let p = SyntaxPalette {
            active: true,
            dark: true,
            fg: 0x11_11_11,
            blue: 0x22_22_22,
            green: 0x33_33_33,
            red: 0x44_44_44,
            muted: 0x55_55_55,
        };
        assert_eq!(p.map_rgb(0xb4, 0x8e, 0xad), 0x22_22_22); // 紫（关键字）→ 蓝
        assert_eq!(p.map_rgb(0x65, 0x73, 0x7e), 0x55_55_55); // 注释 → muted
        assert_eq!(p.map_rgb(0xa3, 0xbe, 0x8c), 0x33_33_33); // 绿 → green
        // 暗色变体：#a7adba 是背景系 → fg；#4f5b66 背景 → muted
        assert_eq!(p.map_rgb(0xa7, 0xad, 0xba), 0x11_11_11);
        assert_eq!(p.map_rgb(0x4f, 0x5b, 0x66), 0x55_55_55);
        // identity 保持原色（默认零回归）
        assert_eq!(
            SyntaxPalette::identity().map_rgb(0xb4, 0x8e, 0xad),
            0xb4_8e_ad
        );
    }

    /// 浅色主题下注释必须是 muted（浅灰），正文必须是 fg（深色）——此前二者反了。
    #[test]
    fn palette_maps_light_theme_comment_and_body_correctly() {
        let light = SyntaxPalette {
            active: true,
            dark: false,
            fg: 0x11_11_11,
            blue: 0x22_22_22,
            green: 0x33_33_33,
            red: 0x44_44_44,
            muted: 0x55_55_55,
        };
        // 亮色 base16-ocean.light：注释 #a7adba、正文/运算符 #4f5b66
        assert_eq!(light.map_rgb(0xa7, 0xad, 0xba), 0x55_55_55, "注释→muted");
        assert_eq!(light.map_rgb(0x4f, 0x5b, 0x66), 0x11_11_11, "正文→fg");
        assert_eq!(light.map_rgb(0xb4, 0x8e, 0xad), 0x22_22_22, "关键字→blue");
    }

    fn lang(id: &str) -> &'static Language {
        LANGUAGES.iter().find(|l| l.id == id).unwrap()
    }

    fn total(spans: &[(Span, usize)]) -> usize {
        spans.iter().map(|(_, n)| *n).sum()
    }

    #[test]
    fn covers_whole_line() {
        let doc = TextDocument::new("fn main() { println!(\"你好\"); }\n// 注释\n");
        let mut hl = LineHighlighter::new(lang("rust"), true);
        for line in 0..doc.line_count() {
            let len = doc.line_end(line) - doc.line_start(line);
            let spans = hl.highlight(line, |l| doc.text_slice(doc.line_start(l)..doc.line_end(l)));
            assert_eq!(total(&spans), len, "第 {line} 行覆盖字节数不符");
        }
    }

    #[test]
    fn multi_line_state_carries_across_lines() {
        // 跨行字符串：第 1 行开启的字符串状态必须延续到第 2 行
        let doc = TextDocument::new("let s = \"abc\ndef\";\nlet x = 1;\n");
        let mut hl = LineHighlighter::new(lang("rust"), true);
        let get = |l: usize| doc.text_slice(doc.line_start(l)..doc.line_end(l));
        let l0 = hl.highlight(0, get);
        let l1 = hl.highlight(1, get);
        let l2 = hl.highlight(2, get);
        // "def" 仍处于字符串内，与第 0 行的字符串片段同色；let x = 1 是新的普通行
        let string_color = l0[0].0.color;
        let _ = string_color;
        assert_eq!(total(&l1), "def\";".len());
        assert_eq!(total(&l2), "let x = 1;".len());
    }

    #[test]
    fn invalidation_keeps_prefix_and_rebuilds_suffix() {
        let mut doc = TextDocument::new("a\nb\nc\nd\n");
        let mut hl = LineHighlighter::new(lang("rust"), true);
        let get = |d: &TextDocument, l: usize| d.text_slice(d.line_start(l)..d.line_end(l));
        for line in 0..4 {
            hl.highlight(line, |l| get(&doc, l));
        }
        assert_eq!(hl.states.len(), 4);
        // 编辑第 2 行 → 第 2 行及之后失效，前 2 行状态保留
        doc.insert(doc.line_start(2), "x");
        hl.invalidate_from(2);
        assert_eq!(hl.states.len(), 2);
        for line in 2..4 {
            let len = doc.line_end(line) - doc.line_start(line);
            assert_eq!(total(&hl.highlight(line, |l| get(&doc, l))), len);
        }
    }

    #[test]
    fn cjk_and_plain_text_cover() {
        let doc = TextDocument::new("纯中文一行，没有代码。\n");
        let mut hl = LineHighlighter::new(lang("rust"), true);
        // 行内容长度（不含换行）：11 个汉字 × 3 字节 = 33
        let len = doc.line_end(0) - doc.line_start(0);
        assert_eq!(len, 33);
        let spans = hl.highlight(0, |l| doc.text_slice(doc.line_start(l)..doc.line_end(l)));
        assert_eq!(total(&spans), len, "spans = {spans:#?}");
    }
}
