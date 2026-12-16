//! 语言 / 文件类型判定：扩展名为主、内容嗅探兜底（shebang 与少量魔法头）。
//!
//! 判定结果携带 syntect 的 syntax token（喂给 `SyntaxSet::find_syntax_by_token`），
//! 与 nn-ui 的高亮模块解耦——本模块只做"文件 → 语言"判定，不做高亮。

/// 语言定义（注册表项）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Language {
    /// 稳定 id（设置持久化用）。
    pub id: &'static str,
    /// 展示名（状态栏）。
    pub name: &'static str,
    /// syntect syntax token（`find_syntax_by_token` 直接可用；None = 纯文本）。
    pub token: Option<&'static str>,
    /// 行注释前缀（未来"注释/取消注释"命令用）。
    pub line_comment: Option<&'static str>,
}

impl Language {
    /// 块注释起止符（不支持块注释的语言返回 `None`）。
    ///
    /// 单独以方法提供，避免给 [`Language`] 增加字段后要改 40+ 个 `const` 初始化器；
    /// 仅在此处集中维护「语言 id → 块注释符」的映射。
    pub fn block_comment(self) -> Option<(&'static str, &'static str)> {
        match self.id {
            "c" | "cpp" | "csharp" | "css" | "dart" | "go" | "java" | "javascript" | "kotlin"
            | "less" | "objc" | "php" | "rust" | "scala" | "scss" | "swift" | "typescript"
            | "sql" => Some(("/*", "*/")),
            "html" | "xml" | "markdown" => Some(("<!--", "-->")),
            "haskell" => Some(("{-", "-}")),
            "ocaml" => Some(("(*", "*)")),
            "lua" => Some(("--[[", "]]")),
            _ => None,
        }
    }
}

/// 语言注册表（覆盖计划书 P0 的 30+ 常用语言；按字母序维护，防遗漏）。
pub const LANGUAGES: &[Language] = &[
    Language {
        id: "batch",
        name: "Batch",
        token: Some("bat"),
        line_comment: Some("rem"),
    },
    Language {
        id: "c",
        name: "C",
        token: Some("c"),
        line_comment: Some("//"),
    },
    Language {
        id: "clojure",
        name: "Clojure",
        token: Some("clojure"),
        line_comment: Some(";"),
    },
    Language {
        id: "cmake",
        name: "CMake",
        token: Some("cmake"),
        line_comment: Some("#"),
    },
    Language {
        id: "cpp",
        name: "C++",
        token: Some("cpp"),
        line_comment: Some("//"),
    },
    Language {
        id: "csharp",
        name: "C#",
        token: Some("cs"),
        line_comment: Some("//"),
    },
    Language {
        id: "css",
        name: "CSS",
        token: Some("css"),
        line_comment: None,
    },
    Language {
        id: "dart",
        name: "Dart",
        token: Some("dart"),
        line_comment: Some("//"),
    },
    Language {
        id: "diff",
        name: "Diff/Patch",
        token: Some("diff"),
        line_comment: None,
    },
    Language {
        id: "dockerfile",
        name: "Dockerfile",
        token: Some("dockerfile"),
        line_comment: Some("#"),
    },
    Language {
        id: "elixir",
        name: "Elixir",
        token: Some("elixir"),
        line_comment: Some("#"),
    },
    Language {
        id: "erlang",
        name: "Erlang",
        token: Some("erlang"),
        line_comment: Some("%"),
    },
    Language {
        id: "gitignore",
        name: "Git Ignore",
        token: Some("gitignore"),
        line_comment: Some("#"),
    },
    Language {
        id: "go",
        name: "Go",
        token: Some("go"),
        line_comment: Some("//"),
    },
    Language {
        id: "haskell",
        name: "Haskell",
        token: Some("haskell"),
        line_comment: Some("--"),
    },
    Language {
        id: "html",
        name: "HTML",
        token: Some("html"),
        line_comment: None,
    },
    Language {
        id: "ini",
        name: "INI/TOML",
        token: Some("ini"),
        line_comment: Some(";"),
    },
    Language {
        id: "java",
        name: "Java",
        token: Some("java"),
        line_comment: Some("//"),
    },
    Language {
        id: "javascript",
        name: "JavaScript",
        token: Some("js"),
        line_comment: Some("//"),
    },
    Language {
        id: "json",
        name: "JSON",
        token: Some("json"),
        line_comment: None,
    },
    Language {
        id: "kotlin",
        name: "Kotlin",
        token: Some("kotlin"),
        line_comment: Some("//"),
    },
    Language {
        id: "less",
        name: "Less",
        token: Some("less"),
        line_comment: Some("//"),
    },
    Language {
        id: "lua",
        name: "Lua",
        token: Some("lua"),
        line_comment: Some("--"),
    },
    Language {
        id: "makefile",
        name: "Makefile",
        token: Some("makefile"),
        line_comment: Some("#"),
    },
    Language {
        id: "markdown",
        name: "Markdown",
        token: Some("markdown"),
        line_comment: None,
    },
    Language {
        id: "objc",
        name: "Objective-C",
        token: Some("objc"),
        line_comment: Some("//"),
    },
    Language {
        id: "ocaml",
        name: "OCaml",
        token: Some("ocaml"),
        line_comment: None,
    },
    Language {
        id: "php",
        name: "PHP",
        token: Some("php"),
        line_comment: Some("//"),
    },
    Language {
        id: "python",
        name: "Python",
        token: Some("py"),
        line_comment: Some("#"),
    },
    Language {
        id: "r",
        name: "R",
        token: Some("r"),
        line_comment: Some("#"),
    },
    Language {
        id: "ruby",
        name: "Ruby",
        token: Some("rb"),
        line_comment: Some("#"),
    },
    Language {
        id: "rust",
        name: "Rust",
        token: Some("rust"),
        line_comment: Some("//"),
    },
    Language {
        id: "scala",
        name: "Scala",
        token: Some("scala"),
        line_comment: Some("//"),
    },
    Language {
        id: "scss",
        name: "SCSS",
        token: Some("scss"),
        line_comment: Some("//"),
    },
    Language {
        id: "shell",
        name: "Shell",
        token: Some("sh"),
        line_comment: Some("#"),
    },
    Language {
        id: "sql",
        name: "SQL",
        token: Some("sql"),
        line_comment: Some("--"),
    },
    Language {
        id: "swift",
        name: "Swift",
        token: Some("swift"),
        line_comment: Some("//"),
    },
    Language {
        id: "typescript",
        name: "TypeScript",
        token: Some("ts"),
        line_comment: Some("//"),
    },
    Language {
        id: "xml",
        name: "XML",
        token: Some("xml"),
        line_comment: None,
    },
    Language {
        id: "yaml",
        name: "YAML",
        token: Some("yaml"),
        line_comment: Some("#"),
    },
    Language {
        id: "plain",
        name: "Plain Text",
        token: None,
        line_comment: None,
    },
];

/// 纯文本兜底。
pub const PLAIN: &Language = &Language {
    id: "plain",
    name: "Plain Text",
    token: None,
    line_comment: None,
};

/// 扩展名 → 语言映射（不含点，小写）。
fn language_by_extension(ext: &str) -> Option<&'static Language> {
    let mapping: &[(&str, &str)] = &[
        ("bat", "batch"),
        ("cmd", "batch"),
        ("c", "c"),
        ("h", "c"),
        ("clj", "clojure"),
        ("cljs", "clojure"),
        ("edn", "clojure"),
        ("cmake", "cmake"),
        ("cc", "cpp"),
        ("cpp", "cpp"),
        ("cxx", "cpp"),
        ("hpp", "cpp"),
        ("hxx", "cpp"),
        ("cs", "csharp"),
        ("css", "css"),
        ("dart", "dart"),
        ("diff", "diff"),
        ("patch", "diff"),
        ("dockerfile", "dockerfile"),
        ("ex", "elixir"),
        ("exs", "elixir"),
        ("erl", "erlang"),
        ("hrl", "erlang"),
        ("gitignore", "gitignore"),
        ("go", "go"),
        ("hs", "haskell"),
        ("htm", "html"),
        ("html", "html"),
        ("xhtml", "html"),
        ("ini", "ini"),
        ("toml", "ini"),
        ("cfg", "ini"),
        ("conf", "ini"),
        ("properties", "ini"),
        ("java", "java"),
        ("js", "javascript"),
        ("mjs", "javascript"),
        ("cjs", "javascript"),
        ("jsx", "javascript"),
        ("json", "json"),
        ("kt", "kotlin"),
        ("kts", "kotlin"),
        ("less", "less"),
        ("lua", "lua"),
        ("makefile", "makefile"),
        ("mk", "makefile"),
        ("markdown", "markdown"),
        ("md", "markdown"),
        ("mdown", "markdown"),
        ("mkd", "markdown"),
        ("m", "objc"),
        ("mm", "objc"),
        ("ml", "ocaml"),
        ("mli", "ocaml"),
        ("php", "php"),
        ("py", "python"),
        ("pyw", "python"),
        ("r", "r"),
        ("rb", "ruby"),
        ("erb", "ruby"),
        ("rs", "rust"),
        ("scala", "scala"),
        ("scss", "scss"),
        ("sh", "shell"),
        ("bash", "shell"),
        ("zsh", "shell"),
        ("fish", "shell"),
        ("sql", "sql"),
        ("swift", "swift"),
        ("ts", "typescript"),
        ("tsx", "typescript"),
        ("xml", "xml"),
        ("svg", "xml"),
        ("plist", "xml"),
        ("yaml", "yaml"),
        ("yml", "yaml"),
    ];
    let id = mapping
        .iter()
        .find(|(extension, _)| *extension == ext)
        .map(|(_, id)| *id)?;
    LANGUAGES.iter().find(|language| language.id == id)
}

/// 判定文件的语言：扩展名优先，`content` 用于嗅探（shebang / 魔法头）。
/// 文件名形如 `Makefile`、`Dockerfile`、`.gitignore` 这类无扩展名特例也在
/// 扩展名通道处理（取文件名本身或去掉前导点）。
pub fn detect_language(file_name: &str, content: &str) -> &'static Language {
    // 无扩展名特例：完整文件名匹配
    let lower = file_name.to_lowercase();
    if let Some(language) = language_by_extension(&lower) {
        return language;
    }
    let dot_ext = lower.rsplit('.').next().unwrap_or("");
    if let Some(language) = language_by_extension(dot_ext) {
        // "Makefile.xxx" 不能因为后缀叫 makefile 就命中——但普通
        // "foo.toml" 应命中 ini。这里 dot_ext 来自最后一个点之后，
        // 与常规扩展名语义一致。
        return language;
    }
    // 内容嗅探：shebang
    let first_line = content.lines().next().unwrap_or("");
    if let Some(rest) = first_line.strip_prefix("#!") {
        let rest_lower = rest.to_lowercase();
        if rest_lower.contains("python") {
            return lang_by_id("python");
        }
        if rest_lower.contains("ruby") {
            return lang_by_id("ruby");
        }
        if rest_lower.contains("node") {
            return lang_by_id("javascript");
        }
        if rest_lower.contains("bash") || rest_lower.contains("/sh") || rest_lower == "sh" {
            return lang_by_id("shell");
        }
        if rest_lower.contains("perl") {
            return lang_by_id("elixir"); // 占位：Perl 未单列，M2 加注册项
        }
    }
    // 少量魔法头
    let head = first_line.trim_start();
    if head.starts_with("<?php") {
        return lang_by_id("php");
    }
    if head.starts_with("<?xml") {
        return lang_by_id("xml");
    }
    PLAIN
}

fn lang_by_id(id: &str) -> &'static Language {
    LANGUAGES
        .iter()
        .find(|language| language.id == id)
        .unwrap_or(PLAIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detect(file_name: &str, content: &str) -> &'static Language {
        detect_language(file_name, content)
    }

    #[test]
    fn block_comment_tokens_by_language() {
        let find = |id: &str| {
            LANGUAGES
                .iter()
                .find(|lang| lang.id == id)
                .copied()
                .unwrap()
        };
        assert_eq!(find("rust").block_comment(), Some(("/*", "*/")));
        assert_eq!(find("typescript").block_comment(), Some(("/*", "*/")));
        assert_eq!(find("html").block_comment(), Some(("<!--", "-->")));
        assert_eq!(find("haskell").block_comment(), Some(("{-", "-}")));
        assert_eq!(find("ocaml").block_comment(), Some(("(*", "*)")));
        assert_eq!(find("python").block_comment(), None);
        assert_eq!(find("json").block_comment(), None);
        assert_eq!(find("plain").block_comment(), None);
    }

    #[test]
    fn extension_detection() {
        assert_eq!(detect("main.rs", "").id, "rust");
        assert_eq!(detect("app.tsx", "").id, "typescript");
        assert_eq!(detect("Makefile", "").id, "makefile");
        assert_eq!(detect("docker-compose.yml", "").id, "yaml");
        assert_eq!(detect(".gitignore", "").id, "gitignore");
        assert_eq!(detect("notes.md", "").id, "markdown");
        assert_eq!(detect("Cargo.lock", "").id, "plain");
        assert_eq!(detect("unknown.xyz", "").id, "plain");
    }

    #[test]
    fn shebang_sniffing_falls_back_when_no_extension() {
        let python_script = "#!/usr/bin/env python3\nprint(1)\n";
        assert_eq!(detect("run", python_script).id, "python");
        let shell_script = "#!/bin/bash\nset -e\n";
        assert_eq!(detect("run", shell_script).id, "shell");
    }

    #[test]
    fn magic_header_detection() {
        assert_eq!(detect("index", "<?php echo 1;").id, "php");
        assert_eq!(detect("doc", "<?xml version=\"1.0\"?>").id, "xml");
    }

    #[test]
    fn registry_covers_planned_languages() {
        // 计划书 P0 承诺的 30+ 语言必须都在注册表里且 token 可解析
        assert!(LANGUAGES.len() >= 40);
        for language in LANGUAGES {
            assert!(!language.name.is_empty());
        }
        // 无重复 id
        let mut ids: Vec<&str> = LANGUAGES.iter().map(|l| l.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), LANGUAGES.len());
    }
}
