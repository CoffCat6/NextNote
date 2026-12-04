//! 文档大纲：从纯文本提取层级条目（不做语法解析，不依赖 LSP）。
//!
//! 三层互补：
//!
//! * **结构化大纲**——Markdown 按 `#` 标题（[`markdown_outline`]）、JSON 按顶层键
//!   （[`json_outline`]）、YAML 按映射键（[`yaml_outline`]）、INI/TOML 按段落
//!   （[`ini_outline`]）：给出真正的「目录」，而不是逐行文本。
//! * **符号表**（[`symbol_outline`]）——按语言配关键字规则，识别函数 / 类 /
//!   结构体 / 常量 / 宏等，给出真实语义与名称；覆盖 Rust / Python / JS·TS / Go /
//!   C 系 / Java / Ruby / PHP / Kotlin / Swift / Elixir / Scala / OCaml / Lua / Dart /
//!   Haskell / Shell / Clojure / R / SQL / CMake（后几种含 `f()`、`CREATE TABLE`、
//!   `f <- function`、`(defn …)`、`f ::` 等特殊声明语法）。
//! * **缩进大纲**（[`indent_outline`]）——按前导空白推断层级的通用兜底。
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
    /// 常量 / 静态变量 / 类型别名（Rust const/static/type、Go const/var 等）。
    Constant,
    /// 宏（Rust `macro_rules!`）。
    Macro,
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
            SymbolKind::Constant => "c",
            SymbolKind::Macro => "m",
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

/// 结构大纲（回退用）：只保留**引入更深缩进块的父行**，跳过叶子正文行。
///
/// 与 [`indent_outline`] 的区别：后者把每个非空行都当条目，纯文本 / 无符号
/// 代码会变成"逐行文本"；这里只留下构成层级结构的父行，更像一份真正的目录。
/// 完全没有缩进结构（每行同级）时返回空——此时没有可提取结构。
pub fn structural_outline(text: &str, tab_width: usize, max_items: usize) -> Vec<OutlineItem> {
    // 先按缩进栈算出每个非空行的层级（与 indent_outline 一致）。
    let mut rows: Vec<(usize, usize, usize, String)> = Vec::new(); // line, width, depth, label
    let mut stack: Vec<usize> = Vec::new();
    for (line, raw) in text.lines().enumerate() {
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
        rows.push((line, width, depth, trimmed.to_string()));
    }
    let mut items = Vec::new();
    for index in 0..rows.len() {
        if items.len() >= max_items {
            break;
        }
        let (line, width, depth, ref label) = rows[index];
        // 下一条非空行缩进更深 → 当前行是父节点
        let is_parent = rows.get(index + 1).is_some_and(|next| next.1 > width);
        if is_parent {
            items.push(OutlineItem {
                depth,
                label: label.clone(),
                line,
                kind: SymbolKind::Block,
            });
        }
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
        "ruby" => RUBY_RULES,
        "php" => PHP_RULES,
        "kotlin" => KOTLIN_RULES,
        "swift" => SWIFT_RULES,
        "elixir" => ELIXIR_RULES,
        "scala" => SCALA_RULES,
        "ocaml" => OCAML_RULES,
        "lua" => LUA_RULES,
        "dart" => DART_RULES,
        "haskell" => HASKELL_RULES,
        "shell" => SHELL_RULES,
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
    SymbolRule {
        keyword: "const",
        kind: SymbolKind::Constant,
    },
    SymbolRule {
        keyword: "static",
        kind: SymbolKind::Constant,
    },
    SymbolRule {
        keyword: "type",
        kind: SymbolKind::Constant,
    },
    SymbolRule {
        keyword: "union",
        kind: SymbolKind::Struct,
    },
    SymbolRule {
        keyword: "macro_rules!",
        kind: SymbolKind::Macro,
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

const GO_RULES: &[SymbolRule] = &[
    SymbolRule {
        keyword: "func",
        kind: SymbolKind::Function,
    },
    SymbolRule {
        keyword: "type",
        kind: SymbolKind::Struct,
    },
    SymbolRule {
        keyword: "const",
        kind: SymbolKind::Constant,
    },
    SymbolRule {
        keyword: "var",
        kind: SymbolKind::Constant,
    },
];

const RUBY_RULES: &[SymbolRule] = &[
    SymbolRule {
        keyword: "def",
        kind: SymbolKind::Function,
    },
    SymbolRule {
        keyword: "class",
        kind: SymbolKind::Class,
    },
    SymbolRule {
        keyword: "module",
        kind: SymbolKind::Module,
    },
];

const PHP_RULES: &[SymbolRule] = &[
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
    SymbolRule {
        keyword: "trait",
        kind: SymbolKind::Trait,
    },
];

const KOTLIN_RULES: &[SymbolRule] = &[
    SymbolRule {
        keyword: "fun",
        kind: SymbolKind::Function,
    },
    SymbolRule {
        keyword: "class",
        kind: SymbolKind::Class,
    },
    SymbolRule {
        keyword: "object",
        kind: SymbolKind::Class,
    },
    SymbolRule {
        keyword: "interface",
        kind: SymbolKind::Interface,
    },
];

const SWIFT_RULES: &[SymbolRule] = &[
    SymbolRule {
        keyword: "func",
        kind: SymbolKind::Function,
    },
    SymbolRule {
        keyword: "class",
        kind: SymbolKind::Class,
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
        keyword: "protocol",
        kind: SymbolKind::Interface,
    },
    SymbolRule {
        keyword: "extension",
        kind: SymbolKind::Module,
    },
];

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
    SymbolRule {
        keyword: "enum",
        kind: SymbolKind::Enum,
    },
];

const ELIXIR_RULES: &[SymbolRule] = &[
    SymbolRule {
        keyword: "defmodule",
        kind: SymbolKind::Module,
    },
    SymbolRule {
        keyword: "defprotocol",
        kind: SymbolKind::Interface,
    },
    SymbolRule {
        keyword: "defmacro",
        kind: SymbolKind::Macro,
    },
    SymbolRule {
        keyword: "defp",
        kind: SymbolKind::Function,
    },
    SymbolRule {
        keyword: "def",
        kind: SymbolKind::Function,
    },
];

const SCALA_RULES: &[SymbolRule] = &[
    SymbolRule {
        keyword: "def",
        kind: SymbolKind::Function,
    },
    SymbolRule {
        keyword: "class",
        kind: SymbolKind::Class,
    },
    SymbolRule {
        keyword: "object",
        kind: SymbolKind::Class,
    },
    SymbolRule {
        keyword: "trait",
        kind: SymbolKind::Trait,
    },
    SymbolRule {
        keyword: "enum",
        kind: SymbolKind::Enum,
    },
    SymbolRule {
        keyword: "type",
        kind: SymbolKind::Constant,
    },
];

const OCAML_RULES: &[SymbolRule] = &[
    SymbolRule {
        keyword: "type",
        kind: SymbolKind::Constant,
    },
    SymbolRule {
        keyword: "module",
        kind: SymbolKind::Module,
    },
    SymbolRule {
        keyword: "class",
        kind: SymbolKind::Class,
    },
    SymbolRule {
        keyword: "val",
        kind: SymbolKind::Constant,
    },
    SymbolRule {
        keyword: "exception",
        kind: SymbolKind::Struct,
    },
];

const LUA_RULES: &[SymbolRule] = &[SymbolRule {
    keyword: "function",
    kind: SymbolKind::Function,
}];

const DART_RULES: &[SymbolRule] = &[
    SymbolRule {
        keyword: "class",
        kind: SymbolKind::Class,
    },
    SymbolRule {
        keyword: "mixin",
        kind: SymbolKind::Class,
    },
    SymbolRule {
        keyword: "extension",
        kind: SymbolKind::Module,
    },
    SymbolRule {
        keyword: "enum",
        kind: SymbolKind::Enum,
    },
    SymbolRule {
        keyword: "typedef",
        kind: SymbolKind::Constant,
    },
];

const HASKELL_RULES: &[SymbolRule] = &[
    SymbolRule {
        keyword: "module",
        kind: SymbolKind::Module,
    },
    SymbolRule {
        keyword: "data",
        kind: SymbolKind::Struct,
    },
    SymbolRule {
        keyword: "newtype",
        kind: SymbolKind::Struct,
    },
    SymbolRule {
        keyword: "type",
        kind: SymbolKind::Constant,
    },
    SymbolRule {
        keyword: "class",
        kind: SymbolKind::Trait,
    },
    SymbolRule {
        keyword: "instance",
        kind: SymbolKind::Impl,
    },
];

const SHELL_RULES: &[SymbolRule] = &[SymbolRule {
    keyword: "function",
    kind: SymbolKind::Function,
}];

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
        // Lua 的 local、Kotlin/Dart 的 open/override/inline/suspend、Scala 的 case、
        // Kotlin 的 data class、OCaml/Rust 的 partial/inner 等前导修饰词
        "local",
        "open",
        "override",
        "inline",
        "suspend",
        "sealed",
        "data",
        "case",
        "inner",
        "partial",
    ];
    let mut rest = trimmed;
    // 最多跳过 4 个修饰词，避免长行无限循环
    for _ in 0..4 {
        let (token, after) = split_token(rest)?;
        if token == rule.keyword {
            return take_name_after(after);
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

/// 从关键字后的剩余文本里取符号名。
///
/// 处理常见变体：
/// * Go 方法接收者：`func (r *Repo) Save()` → `Save`
/// * 带点路径：`def self.foo` / `def Foo.bar` → `foo` / `bar`
fn take_name_after(rest: &str) -> Option<String> {
    let mut rest = rest.trim_start();
    // 跳过方法接收者括号 `(r *Repo)`
    if rest.starts_with('(')
        && let Some(close) = rest.find(')')
    {
        rest = rest[close + 1..].trim_start();
    }
    let mut name = take_identifier(rest)?;
    // 处理 a.b / self.foo：取最后一段（指针 / 命名空间前缀去掉）
    let mut remaining = &rest[name.len()..];
    while remaining.starts_with('.') {
        let next = remaining[1..].trim_start();
        match take_identifier(next) {
            Some(seg) => {
                remaining = &next[seg.len()..];
                name = seg;
            }
            None => break,
        }
    }
    Some(name)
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
    let special = special_supported(language_id);
    if rules.is_empty() && !special {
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
        let found = rules
            .iter()
            .find_map(|rule| match_rule(trimmed, rule).map(|name| (rule.kind, name)))
            .or_else(|| {
                special
                    .then(|| special_symbol(language_id, trimmed))
                    .flatten()
            })
            .map(|(kind, name)| {
                // 仅 Rust 的 impl 块加前缀，避免与同名 struct / enum 混淆；
                // 其他语言的 Impl 语义（如 Haskell instance）不加 Rust 风格前缀。
                if kind == SymbolKind::Impl && language_id == "rust" {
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
        if let Some((kind, name)) = found {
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

/// 这些语言有超出「关键字 + 名称」语法的声明形式，需要专门逐行匹配。
fn special_supported(language_id: &str) -> bool {
    matches!(
        language_id,
        "shell"
            | "cmake"
            | "r"
            | "sql"
            | "haskell"
            | "clojure"
            | "ocaml"
            | "c"
            | "cpp"
            | "csharp"
            | "java"
            | "objc"
    )
}

/// 大小写不敏感地去掉前缀。
fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

/// 处理不属于「关键字 + 名称」的声明语法：
/// shell `f()`、CMake `function(`、R `f <- function`、SQL `CREATE TABLE`、
/// Haskell `f ::`、Clojure `(defn f`。
fn special_symbol(language_id: &str, trimmed: &str) -> Option<(SymbolKind, String)> {
    match language_id {
        "shell" => {
            // name() { ... }
            let name = take_identifier(trimmed)?;
            let rest = trimmed[name.len()..].trim_start();
            rest.starts_with("()")
                .then_some((SymbolKind::Function, name))
        }
        "cmake" => {
            for (kw, kind) in [
                ("function", SymbolKind::Function),
                ("macro", SymbolKind::Macro),
            ] {
                if let Some(rest) = strip_prefix_ci(trimmed, kw)
                    && rest.starts_with('(')
                    && let Some(name) = take_identifier(rest[1..].trim_start())
                {
                    return Some((kind, name));
                }
            }
            None
        }
        "r" => {
            // name <- function(...) 或 name = function(...)
            let pos = trimmed
                .find("<- function")
                .or_else(|| trimmed.find("<-function"))
                .or_else(|| trimmed.find("= function"))
                .or_else(|| trimmed.find("=function"))?;
            let name = take_identifier(trimmed[..pos].trim())?;
            Some((SymbolKind::Function, name))
        }
        "sql" => {
            // CREATE [OR REPLACE] TABLE/VIEW/FUNCTION/PROCEDURE/INDEX/TRIGGER name
            let mut rest = strip_prefix_ci(trimmed, "CREATE")?.trim_start();
            if let Some(after_or) = strip_prefix_ci(rest, "OR") {
                rest = after_or.trim_start();
                if let Some(after_rep) = strip_prefix_ci(rest, "REPLACE") {
                    rest = after_rep.trim_start();
                }
            }
            let kw = take_identifier(rest)?;
            let kind = match kw.to_ascii_uppercase().as_str() {
                "TABLE" | "VIEW" | "TYPE" => SymbolKind::Struct,
                "FUNCTION" | "PROCEDURE" => SymbolKind::Function,
                "INDEX" | "TRIGGER" => SymbolKind::Constant,
                _ => return None,
            };
            let name = take_name_after(&rest[kw.len()..])?;
            Some((kind, name))
        }
        "haskell" => {
            // 顶层函数签名：name :: Type
            let name = take_identifier(trimmed)?;
            let rest = trimmed[name.len()..].trim_start();
            rest.starts_with("::")
                .then_some((SymbolKind::Function, name))
        }
        "ocaml" => {
            // let [rec] name ... —— let 绑定（`let rec` 跳过 rec）
            let after = strip_prefix_ci(trimmed, "let")?;
            if !(after.starts_with(' ') || after.starts_with('\t')) {
                return None;
            }
            let mut rest = after.trim_start();
            if let Some(r) = rest.strip_prefix("rec ") {
                rest = r.trim_start();
            }
            let name = take_identifier(rest)?;
            Some((SymbolKind::Function, name))
        }
        "clojure" => {
            // (defn name ...) 等 Lisp 形式：去掉前导 '('
            let body = trimmed.strip_prefix('(').unwrap_or(trimmed);
            let kw = take_identifier(body)?;
            let kind = match kw.as_str() {
                "defn" | "defmulti" | "defmethod" => SymbolKind::Function,
                "defmacro" => SymbolKind::Macro,
                "defprotocol" => SymbolKind::Interface,
                "defrecord" | "deftype" => SymbolKind::Struct,
                "def" => SymbolKind::Constant,
                "ns" => SymbolKind::Module,
                _ => return None,
            };
            // Clojure 符号可含 `-` `?` `!` `.` 等，直接取关键字后的首个 token，
            // 去掉紧邻的 `)` `]`；ns 的命名空间整段保留。
            let rest = body[kw.len()..].trim_start();
            let name = rest
                .split_whitespace()
                .next()?
                .trim_end_matches([')', ']'])
                .to_string();
            Some((kind, name))
        }
        "c" | "cpp" | "csharp" | "java" | "objc" => {
            // 普通函数定义：int main() { / void Foo::bar() const { / public void run() {。
            // 只认「返回类型 + 名称 + ( + … + ) 后跟 const/override/… 或 {」。
            c_family_function_signature(trimmed)
        }
        _ => None,
    }
}

/// C 系函数定义签名识别：`<返回类型> <name>(...) [const/override/…] {`（或下一行才 `{`）。
///
/// 过滤控制流（if/for/while/switch 等在行首、无返回类型）与调用 / 赋值语句；
/// 模板声明、带 `#` 的预处理行直接跳过。函数指针 / 运算符重载不处理（名字含特殊字符）。
fn c_family_function_signature(trimmed: &str) -> Option<(SymbolKind, String)> {
    const RESERVED: &[&str] = &[
        "if",
        "for",
        "while",
        "switch",
        "else",
        "do",
        "try",
        "catch",
        "finally",
        "return",
        "friend",
        "using",
        "namespace",
        "template",
        "operator",
        "typedef",
        "struct",
        "class",
        "enum",
        "union",
        "export",
        "virtual",
        "explicit",
    ];
    if trimmed.starts_with('#') {
        return None;
    }
    let paren = trimmed.find('(')?;
    let before = trimmed[..paren].trim();
    // 名称是 `(` 前的最后一个 token（允许 :: 与标识符），须在返回类型之后
    let tokens: Vec<&str> = before.split_whitespace().collect();
    let name = *tokens.last()?;
    if name.is_empty()
        || name
            .chars()
            .any(|c| !(c.is_alphanumeric() || c == '_' || c == ':'))
    {
        return None;
    }
    if RESERVED.contains(&name) {
        return None;
    }
    // 名称前须有返回类型（排除控制流；裸 main 视作特例）
    let has_return_type = tokens.len() >= 2 || name == "main";
    if !has_return_type {
        return None;
    }
    if tokens.len() >= 2 && tokens[tokens.len() - 2] == "=" {
        // 赋值 / 调用（x = compute(...)）不是定义
        return None;
    }
    // 平衡括号关闭后：须含 `{`（定义体），或为空 / 仅限定符（多行签名，下一行 `{`）
    let after = &trimmed[paren..];
    let mut depth = 0i32;
    let mut close: Option<usize> = None;
    for (i, c) in after.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = close?;
    let rest = after[close + 1..].trim();
    let rest = rest.trim_start_matches([' ', '\t']);
    // 须以 `{` 结尾为定义体（同行的或下一行的）；`) const`/`) throws …` 等限定符后接 `{` 也认。
    match rest.find('{') {
        None => rest
            .is_empty()
            .then_some((SymbolKind::Function, name.to_string())),
        Some(brace) => {
            let pre = rest[..brace].trim();
            let ok = pre.split_whitespace().all(|t| {
                matches!(
                    t.to_lowercase().as_str(),
                    "const"
                        | "override"
                        | "final"
                        | "noexcept"
                        | "throw"
                        | "throws"
                        | "noexcept(true)"
                        | "noexcept(false)"
                ) || t.chars().all(|c| c.is_alphanumeric())
            });
            ok.then_some((SymbolKind::Function, name.to_string()))
        }
    }
}

/// 当前语言是否支持符号大纲。
pub fn supports_symbols(language_id: &str) -> bool {
    !rules_for(language_id).is_empty() || special_supported(language_id)
}

/// Markdown 标题大纲：按 ATX 标题（`#`~`######`）生成层级目录。
///
/// 跳过围栏代码块（``` / ~~~）与 4 空格 / Tab 缩进的代码块，避免把代码里的
/// `#` 注释误当标题；行尾可选的 `###` 闭包符一并去掉。
pub fn markdown_outline(text: &str, max_items: usize) -> Vec<OutlineItem> {
    let mut items = Vec::new();
    let mut in_fence = false;
    for (line, raw) in text.lines().enumerate() {
        if items.len() >= max_items {
            break;
        }
        let trimmed = raw.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let leading_spaces = raw.chars().take_while(|c| *c == ' ').count();
        if raw.starts_with('\t') || leading_spaces >= 4 {
            continue;
        }
        let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
        if hashes == 0 || hashes > 6 {
            continue;
        }
        let after = &trimmed[hashes..];
        if !(after.starts_with(' ') || after.starts_with('\t')) {
            continue;
        }
        let label = after.trim().trim_end_matches('#').trim();
        if label.is_empty() {
            continue;
        }
        items.push(OutlineItem {
            depth: hashes - 1,
            label: label.to_string(),
            line,
            kind: SymbolKind::Section,
        });
    }
    items
}

/// JSON 顶层键大纲：扫描字符流，深度为 1 的对象键作为条目（美化 / 压缩均可）。
pub fn json_outline(text: &str, max_items: usize) -> Vec<OutlineItem> {
    let mut items = Vec::new();
    let mut depth: i32 = 0;
    let mut in_string = false;
    let mut escaped = false;
    let mut just_closed_string = false;
    let mut current: Vec<u8> = Vec::new();
    let mut line = 0usize;
    for &c in text.as_bytes() {
        if in_string {
            if escaped {
                current.push(c);
                escaped = false;
            } else if c == b'\\' {
                escaped = true;
            } else if c == b'"' {
                in_string = false;
                just_closed_string = true;
            } else {
                if c == b'\n' {
                    line += 1;
                }
                current.push(c);
            }
            continue;
        }
        match c {
            b'"' => {
                in_string = true;
                current.clear();
            }
            b'{' | b'[' => {
                depth += 1;
                just_closed_string = false;
            }
            b'}' | b']' => {
                depth -= 1;
                just_closed_string = false;
            }
            b':' => {
                if just_closed_string && depth == 1 {
                    if items.len() >= max_items {
                        break;
                    }
                    items.push(OutlineItem {
                        depth: 0,
                        label: String::from_utf8_lossy(&current).into_owned(),
                        line,
                        kind: SymbolKind::Section,
                    });
                }
                just_closed_string = false;
            }
            b'\n' => {
                line += 1;
                just_closed_string = false;
            }
            _ => {
                if !c.is_ascii_whitespace() {
                    just_closed_string = false;
                }
            }
        }
    }
    items
}

/// YAML 键大纲：按缩进层级收录映射键（`key:` / `- key:`），跳过纯标量与注释。
pub fn yaml_outline(text: &str, max_items: usize) -> Vec<OutlineItem> {
    let mut items = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    for (line, raw) in text.lines().enumerate() {
        if items.len() >= max_items {
            break;
        }
        let trimmed = raw.trim_start();
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || trimmed.starts_with("---")
            || trimmed.starts_with("...")
        {
            continue;
        }
        let mut body = trimmed;
        while let Some(rest) = body.strip_prefix("- ") {
            body = rest.trim_start();
        }
        let Some(colon) = body.find(':') else {
            continue;
        };
        let key_raw = body[..colon].trim();
        if key_raw.is_empty() {
            continue;
        }
        let quoted = key_raw.starts_with('"') || key_raw.starts_with('\'');
        if !quoted && key_raw.contains(' ') {
            continue;
        }
        let key = key_raw.trim_matches(|c| c == '"' || c == '\'');
        if key.is_empty() {
            continue;
        }
        let width = indent_width(raw, 2);
        while stack.last().is_some_and(|top| width <= *top) {
            stack.pop();
        }
        let depth = stack.len();
        stack.push(width);
        items.push(OutlineItem {
            depth,
            label: key.to_string(),
            line,
            kind: SymbolKind::Section,
        });
    }
    items
}

/// INI / TOML 大纲：段落 `[table]` 为主（TOML 点号表按层级展开）；
/// 尚未出现段落时的顶层 `key = value` 也收录，段落内的键不展开以免噪音。
pub fn ini_outline(text: &str, max_items: usize) -> Vec<OutlineItem> {
    let mut items = Vec::new();
    let mut seen_section = false;
    for (line, raw) in text.lines().enumerate() {
        if items.len() >= max_items {
            break;
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') {
            let inner = trimmed.trim_start_matches('[').trim_end_matches(']').trim();
            if inner.is_empty() {
                continue;
            }
            seen_section = true;
            let depth = inner.matches('.').count();
            items.push(OutlineItem {
                depth,
                label: inner.to_string(),
                line,
                kind: SymbolKind::Section,
            });
        } else if !seen_section && let Some(eq) = trimmed.find('=') {
            let key = trimmed[..eq].trim();
            if !key.is_empty() {
                items.push(OutlineItem {
                    depth: 0,
                    label: key.to_string(),
                    line,
                    kind: SymbolKind::Constant,
                });
            }
        }
    }
    items
}

/// 统一入口：结构化格式（Markdown / JSON / YAML / INI·TOML）走各自的语义大纲；
/// 其余语言优先符号大纲，命名无规则时回落到缩进大纲。
pub fn outline(
    text: &str,
    language_id: &str,
    tab_width: usize,
    max_items: usize,
) -> Vec<OutlineItem> {
    match language_id {
        "markdown" => return markdown_outline(text, max_items),
        "json" => return json_outline(text, max_items),
        "yaml" => return yaml_outline(text, max_items),
        "ini" => return ini_outline(text, max_items),
        _ => {}
    }
    let symbols = symbol_outline(text, language_id, tab_width, max_items);
    if symbols.is_empty() {
        // 回退：只列结构父行，避免把纯文本/无符号代码变成逐行文本。
        structural_outline(text, tab_width, max_items)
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
    fn unknown_language_falls_back_to_structural_outline() {
        // 回退只列「结构父行」：beta 是叶子，被跳过。
        let text = "alpha\n  beta\n";
        let items = outline(text, "unknown-lang", 4, MAX_ITEMS);
        assert_eq!(labels(&items), vec![("alpha", 0)]);
        assert!(!supports_symbols("unknown-lang"));
    }

    #[test]
    fn supported_language_without_symbols_falls_back() {
        // Rust 规则存在，但这段文本没有任何符号声明 → 回落到结构大纲（只留父行）
        let text = "some text\n  nested text\n";
        let items = outline(text, "rust", 4, MAX_ITEMS);
        assert_eq!(labels(&items), vec![("some text", 0)]);
    }

    #[test]
    fn structural_outline_keeps_only_parent_rows() {
        // root/child 有更深子行 → 保留；grand/sibling/flat 是叶子 → 跳过
        let text = "root\n  child\n    grand\n  sibling\nflat\n";
        assert_eq!(
            labels(&structural_outline(text, 4, MAX_ITEMS)),
            vec![("root", 0), ("child", 1)]
        );
        // 全同级（无缩进结构）→ 空
        assert!(structural_outline("a\nb\nc\n", 4, MAX_ITEMS).is_empty());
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
            Constant, Macro,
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

    #[test]
    fn markdown_outline_uses_heading_levels_and_skips_code_fences() {
        let md = "# Title\n\ntext\n\n## Section A\n\n```\n# not a heading\n```\n\n### Sub\n## Section B\n#### deep\n## Trailing ##\n";
        let items = markdown_outline(md, MAX_ITEMS);
        assert_eq!(
            labels(&items),
            vec![
                ("Title", 0),
                ("Section A", 1),
                ("Sub", 2),
                ("Section B", 1),
                ("deep", 3),
                ("Trailing", 1),
            ]
        );
        assert_eq!(items[0].kind, SymbolKind::Section);
    }

    #[test]
    fn json_outline_lists_top_level_keys_pretty_and_minified() {
        let pretty = "{\n  \"name\": \"x\",\n  \"nested\": { \"a\": 1 },\n  \"list\": [1, 2],\n  \"url\": \"http://x\"\n}\n";
        let names: Vec<_> = json_outline(pretty, MAX_ITEMS)
            .into_iter()
            .map(|i| i.label)
            .collect();
        assert_eq!(names, vec!["name", "nested", "list", "url"]);

        let mini = "{\"a\":1,\"b\":{\"c\":2}}";
        let names: Vec<_> = json_outline(mini, MAX_ITEMS)
            .into_iter()
            .map(|i| i.label)
            .collect();
        assert_eq!(names, vec!["a", "b"], "嵌套对象里的键不当作顶层键");
    }

    #[test]
    fn yaml_outline_tracks_key_hierarchy() {
        let y = "name: demo\nserver:\n  host: localhost\n  port: 8080\nlist:\n  - one\n  - name: two\n    value: 3\n";
        let items = yaml_outline(y, MAX_ITEMS);
        assert_eq!(
            labels(&items),
            vec![
                ("name", 0),
                ("server", 0),
                ("host", 1),
                ("port", 1),
                ("list", 0),
                ("name", 1),
                ("value", 2),
            ]
        );
    }

    #[test]
    fn ini_outline_uses_sections_and_pre_section_top_keys() {
        let t = "title = \"demo\"\n\n[owner]\nname = \"x\"\n\n[database]\nserver = \"1\"\n\n[a.b]\nx = 1\n";
        let items = ini_outline(t, MAX_ITEMS);
        assert_eq!(
            labels(&items),
            vec![("title", 0), ("owner", 0), ("database", 0), ("a.b", 1)],
            "段落为主；段落内的键不展开；TOML 点号表按层级"
        );
        assert_eq!(items[0].kind, SymbolKind::Constant);
        assert_eq!(items[1].kind, SymbolKind::Section);
    }

    #[test]
    fn rust_extended_symbols_cover_const_type_and_macro() {
        let text = "pub const MAX: u32 = 5;\nstatic NAME: &str = \"x\";\ntype Alias = u32;\nmacro_rules! my_macro {}\nunion U { a: u32 }\nconst fn helper() {}\n";
        let items = symbol_outline(text, "rust", 4, MAX_ITEMS);
        assert_eq!(
            labels(&items),
            vec![
                ("MAX", 0),
                ("NAME", 0),
                ("Alias", 0),
                ("my_macro", 0),
                ("U", 0),
                ("helper", 0),
            ],
            "const/static/type/宏/union 都应识别；const fn 仍归为函数"
        );
        assert_eq!(items[0].kind, SymbolKind::Constant);
        assert_eq!(items[3].kind, SymbolKind::Macro);
        assert_eq!(items[5].kind, SymbolKind::Function);
    }

    #[test]
    fn go_methods_with_receivers_are_extracted() {
        let go =
            "type Repo struct{}\nfunc (r *Repo) Save() {}\nfunc New() *Repo {}\nconst Max = 3\n";
        let items = symbol_outline(go, "go", 4, MAX_ITEMS);
        assert_eq!(
            labels(&items),
            vec![("Repo", 0), ("Save", 0), ("New", 0), ("Max", 0)]
        );
    }

    #[test]
    fn ruby_and_php_symbols() {
        let ruby = "module Utils\n  def self.helper\n  end\nend\nclass Widget\nend\n";
        assert_eq!(
            labels(&symbol_outline(ruby, "ruby", 4, MAX_ITEMS)),
            vec![("Utils", 0), ("helper", 1), ("Widget", 0)]
        );
        let php = "<?php\nclass Foo {}\npublic function bar() {}\ninterface Baz {}\ntrait T {}\n";
        assert_eq!(
            labels(&symbol_outline(php, "php", 4, MAX_ITEMS)),
            vec![("Foo", 0), ("bar", 0), ("Baz", 0), ("T", 0)]
        );
    }

    #[test]
    fn outline_dispatch_routes_structured_languages() {
        assert_eq!(
            labels(&outline("# A\n## B\n", "markdown", 4, MAX_ITEMS)),
            vec![("A", 0), ("B", 1)]
        );
        assert_eq!(
            labels(&outline("{\"x\":1}", "json", 4, MAX_ITEMS)),
            vec![("x", 0)]
        );
        assert_eq!(
            labels(&outline("k: v\n", "yaml", 4, MAX_ITEMS)),
            vec![("k", 0)]
        );
        assert_eq!(
            labels(&outline("[s]\nk=1\n", "ini", 4, MAX_ITEMS)),
            vec![("s", 0)]
        );
    }

    #[test]
    fn extended_language_rules() {
        // Elixir
        let elixir = "defmodule MyApp do\n  def hello(x) do\n  end\n  defp priv do\n  end\n  defmacro mac do\n  end\nend\n";
        assert_eq!(
            labels(&symbol_outline(elixir, "elixir", 4, MAX_ITEMS)),
            vec![("MyApp", 0), ("hello", 1), ("priv", 1), ("mac", 1)]
        );
        // Scala（case class 走修饰词）
        let scala =
            "object Main {\n  def run(): Unit = {}\n}\ncase class Point(x: Int)\ntrait Shape\n";
        assert_eq!(
            labels(&symbol_outline(scala, "scala", 4, MAX_ITEMS)),
            vec![("Main", 0), ("run", 1), ("Point", 0), ("Shape", 0)]
        );
        // OCaml（let rec）
        let ocaml = "let rec fact n = n\ntype color = Red\nmodule M = struct end\n";
        assert_eq!(
            labels(&symbol_outline(ocaml, "ocaml", 4, MAX_ITEMS)),
            vec![("fact", 0), ("color", 0), ("M", 0)]
        );
        // Lua（local function）
        let lua = "local function helper()\nend\nfunction M.run(x)\nend\n";
        assert_eq!(
            labels(&symbol_outline(lua, "lua", 4, MAX_ITEMS)),
            vec![("helper", 0), ("run", 0)]
        );
        // Dart
        let dart = "class Widget {}\nmixin Foo {}\nextension BarExt on String {}\nenum Color { red }\ntypedef Callback = void Function();\n";
        assert_eq!(
            labels(&symbol_outline(dart, "dart", 4, MAX_ITEMS)),
            vec![
                ("Widget", 0),
                ("Foo", 0),
                ("BarExt", 0),
                ("Color", 0),
                ("Callback", 0),
            ]
        );
    }

    #[test]
    fn special_syntax_languages() {
        // Haskell：data / class / instance 规则 + `f ::` 签名
        let hs = "module Main where\ndata Shape = Circle\nclass Show a where\ninstance Show Shape where\narea :: Shape -> Double\n";
        assert_eq!(
            labels(&symbol_outline(hs, "haskell", 4, MAX_ITEMS)),
            vec![
                ("Main", 0),
                ("Shape", 0),
                ("Show", 0),
                ("Show", 0),
                ("area", 0),
            ]
        );
        // shell：function 关键字 + name() 形式
        let sh = "function deploy {\n  echo hi\n}\nbuild() {\n  make\n}\n";
        assert_eq!(
            labels(&symbol_outline(sh, "shell", 4, MAX_ITEMS)),
            vec![("deploy", 0), ("build", 0)]
        );
        // CMake
        let cm = "function(my_add target)\nendfunction()\nmacro(my_macro)\nendmacro()\n";
        assert_eq!(
            labels(&symbol_outline(cm, "cmake", 4, MAX_ITEMS)),
            vec![("my_add", 0), ("my_macro", 0)]
        );
        // R
        let r = "analyze <- function(data) {}\nplot_data = function(x) {}\n";
        assert_eq!(
            labels(&symbol_outline(r, "r", 4, MAX_ITEMS)),
            vec![("analyze", 0), ("plot_data", 0)]
        );
        // SQL
        let sql = "CREATE TABLE users (id INT);\nCREATE OR REPLACE VIEW active_users AS SELECT 1;\nCREATE FUNCTION get_user() RETURNS INT;\n";
        assert_eq!(
            labels(&symbol_outline(sql, "sql", 4, MAX_ITEMS)),
            vec![("users", 0), ("active_users", 0), ("get_user", 0)]
        );
        // Clojure（符号可含 '-'；ns 命名空间带点）
        let clj = "(ns my.app.core)\n(defn handler [req] nil)\n(defmacro with-x [& body] nil)\n(defrecord Point [x y])\n";
        assert_eq!(
            labels(&symbol_outline(clj, "clojure", 4, MAX_ITEMS)),
            vec![
                ("my.app.core", 0),
                ("handler", 0),
                ("with-x", 0),
                ("Point", 0),
            ]
        );
    }

    #[test]
    fn c_family_function_definitions_and_negatives() {
        // C：只有 preprocessor、main、helper；field 声明（非定义）排除
        let c = "#include <stdio.h>\nint main(int argc, char** argv) {\n  return 0;\n}\nvoid helper(void) {\n}\nstatic bool flag;\n";
        assert_eq!(
            labels(&symbol_outline(c, "c", 4, MAX_ITEMS)),
            vec![("main", 0), ("helper", 0)]
        );
        // C++：类外成员函数带 :: 返回类型
        let cpp = "namespace ns {\n}\nvoid Foo::bar() const {\n}\nint Foo::baz(int x) {\n}\n";
        assert_eq!(
            labels(&symbol_outline(cpp, "cpp", 4, MAX_ITEMS)),
            vec![("Foo::bar", 0), ("Foo::baz", 0)]
        );
        // Java：类内方法（public void run）识别，字段排除
        let java = "class A {\n  public void run() {\n  }\n  private int count;\n}\n";
        assert_eq!(
            labels(&symbol_outline(java, "java", 4, MAX_ITEMS)),
            vec![("A", 0), ("run", 1)]
        );
        // 负例：控制流、调用、赋值均不当作符号
        let neg = "if (a) {\n}\nfor (;;) {\n}\nx = compute(y);\nwhile (p) {\n}\n";
        assert!(symbol_outline(neg, "cpp", 4, MAX_ITEMS).is_empty());
    }
}
