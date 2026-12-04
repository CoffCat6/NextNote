//! 文档大纲：从纯文本提取层级条目（不做语法解析，不依赖 LSP）。
//!
//! 两层互补：
//!
//! * **缩进大纲**（[`indent_outline`]）——按前导空白推断层级，全语言通用，
//!   零配置；缺点是粒度只到「行」，看不出这行是函数还是变量。
//! * **符号表**（[`symbol_outline`]）——按语言配关键字规则，识别函数 / 类 /
//!   结构体等，给出真实语义与名称；只覆盖手写了规则的语言，其余回落到缩进大纲。
//!
//! 设计取舍：不碰 syntect 的 scope（那是为着色设计的，做符号提取在嵌套结构上会错），
//! 也不用 tree-sitter（新依赖 + 每种语言一个 grammar，与「轻量编辑器」定位不符）。

/// 大纲条目类别（决定图标 / 缩进后的显示）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolKind {
    /// 缩进大纲的通用条目。
    Block,
    Function,
    Class,
    Struct,
    Enum,
    Trait,
    Interface,
    Module,
    Impl,
    Section,
}

impl SymbolKind {
    /// 单字符前缀标记（简洁 UI 用）。
    pub fn marker(self) -> &'static str {
        match self {
            SymbolKind::Block => "·",
            SymbolKind::Function => "ƒ",
            SymbolKind::Class => "C",
            SymbolKind::Struct => "S",
            SymbolKind::Enum => "E",
            SymbolKind::Trait => "T",
            SymbolKind::Interface => "I",
            SymbolKind::Module => "M",
            SymbolKind::Impl => "i",
            SymbolKind::Section => "#",
        }
    }
}

/// 一条大纲条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineItem {
    /// 层级（0 起，渲染时换算缩进）。
    pub depth: usize,
    /// 显示文本（已裁剪前导空白；符号条目为识别出的名称）。
    pub label: String,
    /// 所在逻辑行（0 起），点击跳转用。
    pub line: usize,
    pub kind: SymbolKind,
}

/// 单条大纲的最大条目数（防超大文件把面板撑爆）。
pub const MAX_ITEMS: usize = 4000;

/// 前导空白折算的缩进宽度（Tab 按 `tab_width` 展开）。
fn indent_width(text: &str, tab_width: usize) -> usize {
    let mut width = 0;
    for ch in text.chars() {
        match ch {
            ' ' => width += 1,
            '\t' => width += tab_width.max(1),
            _ => break,
        }
    }
    width
}

/// 缩进大纲：每个非空行一条，层级按前导缩进归一化。
///
/// 空行不产生条目；层级取「当前行在缩进栈中的深度」，
/// 因此不同宽度混用（2 空格 / 4 空格 / Tab）也能得到合理层级。
pub fn indent_outline(text: &str, tab_width: usize, max_items: usize) -> Vec<OutlineItem> {
    let mut items = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    for (line, raw) in text.lines().enumerate() {
        if items.len() >= max_items {
            break;
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let width = indent_width(raw, tab_width);
        while stack.last().is_some_and(|top| width <= *top) {
            stack.pop();
        }
        let depth = stack.len();
        stack.push(width);
        items.push(OutlineItem {
            depth,
            label: trimmed.to_string(),
            line,
            kind: SymbolKind::Block,
        });
    }
    items
}

/// 一条符号规则：行首关键字 → 类别。
#[derive(Debug, Clone, Copy)]
pub struct SymbolRule {
    /// 行首关键字（如 `fn`、`class`、`type`），要求后面紧跟空白。
    pub keyword: &'static str,
    pub kind: SymbolKind,
}

/// 按语言取符号规则；未收录的语言返回空表（调用方回落到缩进大纲）。
fn rules_for(language_id: &str) -> &'static [SymbolRule] {
    match language_id {
        "rust" => RUST_RULES,
        "python" => PYTHON_RULES,
        "javascript" | "typescript" | "jsx" | "tsx" => JS_RULES,
        "go" => GO_RULES,
        "c" | "cpp" | "csharp" | "java" => C_FAMILY_RULES,
        _ => &[],
    }
}

const RUST_RULES: &[SymbolRule] = &[
    SymbolRule {
        keyword: "fn",
        kind: SymbolKind::Function,
    },
    SymbolRule {
        keyword: "struct",
        kind: SymbolKind::Struct,
    },
    SymbolRule {
        keyword: "enum",
        kind: SymbolKind::Enum,
    },
    SymbolRule {
        keyword: "trait",
        kind: SymbolKind::Trait,
    },
    SymbolRule {
        keyword: "mod",
        kind: SymbolKind::Module,
    },
    SymbolRule {
        keyword: "impl",
        kind: SymbolKind::Impl,
    },
];

const PYTHON_RULES: &[SymbolRule] = &[
    SymbolRule {
        keyword: "def",
        kind: SymbolKind::Function,
    },
    SymbolRule {
        keyword: "class",
        kind: SymbolKind::Class,
    },
];

const JS_RULES: &[SymbolRule] = &[
    SymbolRule {
        keyword: "function",
        kind: SymbolKind::Function,
    },
    SymbolRule {
        keyword: "class",
        kind: SymbolKind::Class,
    },
    SymbolRule {
        keyword: "interface",
        kind: SymbolKind::Interface,
    },
];

const GO_RULES: &[SymbolRule] = &[SymbolRule {
    keyword: "func",
    kind: SymbolKind::Function,
}];

const C_FAMILY_RULES: &[SymbolRule] = &[
    SymbolRule {
        keyword: "class",
        kind: SymbolKind::Class,
    },
    SymbolRule {
        keyword: "struct",
        kind: SymbolKind::Struct,
    },
    SymbolRule {
        keyword: "interface",
        kind: SymbolKind::Interface,
    },
];

/// 取行首标识符（字母 / 下划线 / $ 开头，后接字母数字下划线 $）。
fn take_identifier(text: &str) -> Option<String> {
    let mut chars = text.char_indices();
    let (_, first) = chars.next()?;
    if !(first.is_alphabetic() || first == '_' || first == '$') {
        return None;
    }
    let mut end = first.len_utf8();
    for (index, ch) in chars {
        if ch.is_alphanumeric() || ch == '_' || ch == '$' {
            end = index + ch.len_utf8();
        } else {
            break;
        }
    }
    Some(text[..end].to_string())
}

/// 在已 trim_start 的行上匹配规则：跳过修饰词后命中关键字再取名称。
///
/// 只检查**行首若干 token**，不整行搜索——避免把函数体里的调用点当成声明。
fn match_rule(trimmed: &str, rule: &SymbolRule) -> Option<String> {
    // 允许的前导修饰词（Rust 的 pub / async / unsafe / const，Java 的 public 等）
    const MODIFIERS: &[&str] = &[
        "pub",
        "pub(crate)",
        "pub(super)",
        "const",
        "async",
        "unsafe",
        "extern",
        "default",
        "export",
        "public",
        "private",
        "protected",
        "final",
        "abstract",
        "static",
        "typedef",
        "type",
    ];
    let mut rest = trimmed;
    // 最多跳过 4 个修饰词，避免长行无限循环
    for _ in 0..4 {
        let (token, after) = split_token(rest)?;
        if token == rule.keyword {
            let after = after.trim_start();
            return take_identifier(after);
        }
        if MODIFIERS.contains(&token) {
            rest = after.trim_start();
            continue;
        }
        return None;
    }
    None
}

/// 切出首个 token 与其后剩余文本。
fn split_token(text: &str) -> Option<(&str, &str)> {
    let split = text.find(char::is_whitespace).unwrap_or(text.len());
    if split == 0 {
        return None;
    }
    let (token, rest) = text.split_at(split);
    Some((token, rest))
}

/// 符号大纲：逐行匹配语言规则，命中则产出一条带语义的条目。
///
/// `depth` 仍由缩进决定（成员函数缩进更深时自动成为子项），
/// 因此 `impl` 块里的 `fn` 会自然挂在 `impl` 下面。
pub fn symbol_outline(
    text: &str,
    language_id: &str,
    tab_width: usize,
    max_items: usize,
) -> Vec<OutlineItem> {
    let rules = rules_for(language_id);
    if rules.is_empty() {
        return Vec::new();
    }
    let mut items = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    for (line, raw) in text.lines().enumerate() {
        if items.len() >= max_items {
            break;
        }
        let trimmed = raw.trim_start();
        if trimmed.is_empty() {
            continue;
        }
        let width = indent_width(raw, tab_width);
        let matched = rules
            .iter()
            .find_map(|rule| match_rule(trimmed, rule).map(|name| (rule.kind, name)))
            .map(|(kind, name)| {
                // impl 块的标签加前缀，避免与同名 struct / enum 在列表里混淆
                if kind == SymbolKind::Impl {
                    (kind, format!("impl {name}"))
                } else {
                    (kind, name)
                }
            });
        while stack.last().is_some_and(|top| width <= *top) {
            stack.pop();
        }
        let depth = stack.len();
        stack.push(width);
        if let Some((kind, name)) = matched {
            items.push(OutlineItem {
                depth,
                label: name,
                line,
                kind,
            });
        }
    }
    items
}

/// 当前语言是否支持符号大纲。
pub fn supports_symbols(language_id: &str) -> bool {
    !rules_for(language_id).is_empty()
}

/// 统一入口：优先符号大纲，无规则时回落到缩进大纲。
pub fn outline(
    text: &str,
    language_id: &str,
    tab_width: usize,
    max_items: usize,
) -> Vec<OutlineItem> {
    let symbols = symbol_outline(text, language_id, tab_width, max_items);
    if symbols.is_empty() {
        indent_outline(text, tab_width, max_items)
    } else {
        symbols
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(items: &[OutlineItem]) -> Vec<(&str, usize)> {
        items
            .iter()
            .map(|item| (item.label.as_str(), item.depth))
            .collect()
    }

    #[test]
    fn indent_outline_tracks_depth_by_indentation() {
        let text = "root\n  child\n    grand\n  sibling\nflat\n";
        let items = indent_outline(text, 4, MAX_ITEMS);
        assert_eq!(
            labels(&items),
            vec![
                ("root", 0),
                ("child", 1),
                ("grand", 2),
                ("sibling", 1),
                ("flat", 0)
            ]
        );
        assert_eq!(items[2].line, 2, "行号应是 0 起的逻辑行");
    }

    #[test]
    fn indent_outline_skips_blank_lines() {
        let text = "a\n\n\n  b\n";
        let items = indent_outline(text, 4, MAX_ITEMS);
        assert_eq!(labels(&items), vec![("a", 0), ("b", 1)]);
        assert_eq!(items[1].line, 3, "空行不影响行号");
    }

    #[test]
    fn tab_and_space_indents_are_comparable() {
        // Tab 按 tab_width 展开，与等宽空格同层级
        let text = "a\n\tb\n    c\n";
        let items = indent_outline(text, 4, MAX_ITEMS);
        assert_eq!(labels(&items), vec![("a", 0), ("b", 1), ("c", 1)]);
    }

    #[test]
    fn rust_symbols_extract_functions_and_types() {
        let text = "pub fn alpha() {}\nstruct Beta;\nimpl Beta {\n    fn gamma(&self) {}\n}\n";
        let items = symbol_outline(text, "rust", 4, MAX_ITEMS);
        let found = labels(&items);
        assert_eq!(
            found,
            vec![("alpha", 0), ("Beta", 0), ("impl Beta", 0), ("gamma", 1)],
            "应识别函数 / 结构体 / impl，且成员函数缩进更深"
        );
        assert_eq!(items[0].kind, SymbolKind::Function);
        assert_eq!(items[1].kind, SymbolKind::Struct);
        assert_eq!(items[2].kind, SymbolKind::Impl);
    }

    #[test]
    fn rust_symbols_skip_call_sites_and_comments() {
        let text = "// fn not_real()\n    alpha();\nfn real() {}\n";
        let items = symbol_outline(text, "rust", 4, MAX_ITEMS);
        assert_eq!(labels(&items), vec![("real", 0)], "只认行首声明");
    }

    #[test]
    fn python_and_js_symbols() {
        let py = "def handler(request):\n    pass\nclass Service:\n    pass\n";
        assert_eq!(
            labels(&symbol_outline(py, "python", 4, MAX_ITEMS)),
            vec![("handler", 0), ("Service", 0)]
        );
        let js = "export function boot() {}\nclass App {}\ninterface Shape {}\n";
        assert_eq!(
            labels(&symbol_outline(js, "javascript", 4, MAX_ITEMS)),
            vec![("boot", 0), ("App", 0), ("Shape", 0)]
        );
    }

    #[test]
    fn unknown_language_falls_back_to_indent_outline() {
        let text = "alpha\n  beta\n";
        let items = outline(text, "unknown-lang", 4, MAX_ITEMS);
        assert_eq!(labels(&items), vec![("alpha", 0), ("beta", 1)]);
        assert!(!supports_symbols("unknown-lang"));
    }

    #[test]
    fn supported_language_without_symbols_falls_back() {
        // Rust 规则存在，但这段文本没有任何符号声明 → 回落到缩进大纲
        let text = "some text\n  nested text\n";
        let items = outline(text, "rust", 4, MAX_ITEMS);
        assert_eq!(labels(&items), vec![("some text", 0), ("nested text", 1)]);
    }

    #[test]
    fn max_items_caps_output() {
        let text = (0..100)
            .map(|index| format!("line{index}\n"))
            .collect::<String>();
        let items = indent_outline(&text, 4, 10);
        assert_eq!(items.len(), 10, "超出上限应截断");
    }

    #[test]
    fn symbol_kind_markers_are_distinct() {
        use SymbolKind::*;
        let all = [
            Block, Function, Class, Struct, Enum, Trait, Interface, Module, Impl, Section,
        ];
        let markers: Vec<&'static str> = all.iter().map(|kind| kind.marker()).collect();
        let mut unique = markers.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), markers.len(), "每个类别的标记应互不相同");
    }

    #[test]
    fn impl_block_is_labelled_distinctly_from_the_type() {
        // struct 与 impl 同名是常态：列表里必须能区分，否则视觉上像是重复条目
        let text = "struct Config;\nimpl Config {\n    fn build() {}\n}\n";
        let items = symbol_outline(text, "rust", 4, MAX_ITEMS);
        assert_eq!(
            labels(&items),
            vec![("Config", 0), ("impl Config", 0), ("build", 1)]
        );
    }
}
