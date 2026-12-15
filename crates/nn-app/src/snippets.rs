//! 用户代码片段：读取 `config_dir/snippets.json`（`[{prefix, body}]`），
//! 缺省或损坏时使用内置样例。模板支持 `$1` / `${1:默认}` / `$0` 占位符。

use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone)]
struct SnippetSpec {
    prefix: String,
    body: String,
}

/// 读取用户片段；文件缺失 / 损坏时回退内置样例。
pub fn load() -> Vec<(String, String)> {
    let path = nn_platform::config_dir().join("snippets.json");
    if let Ok(text) = std::fs::read_to_string(&path)
        && let Ok(specs) = serde_json::from_str::<Vec<SnippetSpec>>(&text)
    {
        let pairs: Vec<(String, String)> = specs
            .into_iter()
            .filter(|spec| !spec.prefix.trim().is_empty())
            .map(|spec| (spec.prefix, spec.body))
            .collect();
        if !pairs.is_empty() {
            return pairs;
        }
    }
    defaults()
}

fn defaults() -> Vec<(String, String)> {
    vec![
        (
            "for".to_string(),
            "for ${1:i} in ${2:0..n} {\n    $0\n}".to_string(),
        ),
        ("if".to_string(), "if ${1:cond} {\n    $0\n}".to_string()),
        ("fn".to_string(), "fn ${1:name}() {\n    $0\n}".to_string()),
        (
            "match".to_string(),
            "match ${1:value} {\n    $0\n}".to_string(),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_nonempty_and_prefix_unique() {
        let snippets = defaults();
        assert!(snippets.len() >= 3);
        let mut prefixes: Vec<&String> = snippets.iter().map(|(p, _)| p).collect();
        prefixes.sort();
        prefixes.dedup();
        assert_eq!(prefixes.len(), snippets.len());
        assert!(snippets.iter().all(|(_, body)| body.contains('$')));
    }
}
