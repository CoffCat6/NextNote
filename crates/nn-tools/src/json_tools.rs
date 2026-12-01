//! JSON 工具：格式化 / 压缩 / 校验（带行列定位）/ JSON↔TOML 互转。

use serde_json::Value;

/// 校验 JSON；出错时返回 (信息, 1 起行列)。
pub fn validate(text: &str) -> Result<(), (String, usize, usize)> {
    match serde_json::from_str::<Value>(text) {
        Ok(_) => Ok(()),
        Err(err) => {
            let (line, col) = error_position(&err);
            Err((err.to_string(), line, col))
        }
    }
}

/// 定位 serde_json 错误的 1 起行列（err.column 是 0 起字节列）。
fn error_position(err: &serde_json::Error) -> (usize, usize) {
    (err.line().max(1), err.column() + 1)
}

/// 格式化（美化，2 空格缩进）。
pub fn format_pretty(text: &str) -> Result<String, String> {
    let value: Value = serde_json::from_str(text).map_err(|err| err.to_string())?;
    serde_json::to_string_pretty(&value).map_err(|err| err.to_string())
}

/// 压缩（无空白）。
pub fn compact(text: &str) -> Result<String, String> {
    let value: Value = serde_json::from_str(text).map_err(|err| err.to_string())?;
    serde_json::to_string(&value).map_err(|err| err.to_string())
}

/// JSON 文本 → TOML 文本（数组的数组与 null 不被 TOML 支持，如实报错）。
pub fn json_to_toml(text: &str) -> Result<String, String> {
    let value: Value = serde_json::from_str(text).map_err(|err| err.to_string())?;
    let toml = to_toml("", &value)?;
    Ok(toml.trim_end().to_string() + "\n")
}

/// TOML 文本 → JSON 文本（美化）。
pub fn toml_to_json(text: &str) -> Result<String, String> {
    let value: toml::Value = toml::from_str(text).map_err(|err| err.to_string())?;
    let json = toml_to_json_value(&value);
    serde_json::to_string_pretty(&json).map_err(|err| err.to_string())
}

fn to_toml(prefix: &str, value: &Value) -> Result<String, String> {
    match value {
        Value::Object(map) => {
            let mut out = String::new();
            // 先标量后子表（TOML 要求表在标量之后）
            let mut tables: Vec<(&String, &Value)> = Vec::new();
            for (key, val) in map {
                match val {
                    Value::Object(_) | Value::Array(_) if !is_array_of_scalars(val) => {
                        tables.push((key, val))
                    }
                    _ => {
                        let line = toml_scalar(val)?;
                        out.push_str(&format!("{} = {}\n", toml_key(key), line));
                    }
                }
            }
            for (key, val) in tables {
                let full = if prefix.is_empty() {
                    toml_key(key)
                } else {
                    format!("{prefix}.{}", toml_key(key))
                };
                match val {
                    Value::Array(items) => {
                        // 数组的表（array of tables）
                        for item in items {
                            out.push_str(&format!("[[{full}]]\n"));
                            out.push_str(&to_toml(&full, item)?);
                        }
                    }
                    _ => {
                        out.push_str(&format!("[{full}]\n"));
                        out.push_str(&to_toml(&full, val)?);
                    }
                }
            }
            Ok(out)
        }
        Value::Null => Err("TOML 不支持 null".to_string()),
        _ => Ok(format!("{}\n", toml_scalar(value)?)),
    }
}

fn toml_scalar(value: &Value) -> Result<String, String> {
    match value {
        Value::Bool(b) => Ok(b.to_string()),
        Value::Number(n) => Ok(n.to_string()),
        Value::String(s) => Ok(toml_string(s)),
        Value::Array(items) => {
            let parts: Result<Vec<String>, String> = items.iter().map(toml_scalar).collect();
            let parts = parts?;
            Ok(format!("[{}]", parts.join(", ")))
        }
        Value::Object(_) => Err("嵌套表应作为 [table] 输出".to_string()),
        Value::Null => Err("TOML 不支持 null".to_string()),
    }
}

fn is_array_of_scalars(value: &Value) -> bool {
    match value {
        Value::Array(items) => items
            .iter()
            .all(|item| !matches!(item, Value::Object(_) | Value::Array(_))),
        _ => false,
    }
}

fn toml_key(key: &str) -> String {
    if key
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && !key.is_empty()
    {
        key.to_string()
    } else {
        toml_string(key)
    }
}

fn toml_string(s: &str) -> String {
    format!("{:?}", s)
}

fn toml_to_json_value(value: &toml::Value) -> Value {
    match value {
        toml::Value::String(s) => Value::String(s.clone()),
        toml::Value::Integer(i) => Value::Number((*i).into()),
        toml::Value::Float(f) => serde_json::Number::from_f64(*f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        toml::Value::Boolean(b) => Value::Bool(*b),
        toml::Value::Datetime(dt) => Value::String(dt.to_string()),
        toml::Value::Array(items) => Value::Array(items.iter().map(toml_to_json_value).collect()),
        toml::Value::Table(map) => {
            let mut out = serde_json::Map::new();
            for (key, val) in map {
                out.insert(key.clone(), toml_to_json_value(val));
            }
            Value::Object(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_reports_line_col() {
        assert!(validate("{\"a\": 1}").is_ok());
        let err = validate("{\"a\": }").unwrap_err();
        assert_eq!(err.1, 1, "错误在第 1 行");
        assert!(err.2 > 0, "列号 1 起");
    }

    #[test]
    fn pretty_and_compact_roundtrip() {
        let compacted = compact("{\"a\": [1, 2], \"b\": {\"c\": true}}").unwrap();
        assert_eq!(compacted, r#"{"a":[1,2],"b":{"c":true}}"#);
        let pretty = format_pretty(&compacted).unwrap();
        assert!(pretty.contains("\n  \"a\""));
        assert_eq!(compact(&pretty).unwrap(), compacted);
    }

    #[test]
    fn json_to_toml_tables_and_scalars() {
        let json = r#"{"name": "next", "n": 3, "nested": {"x": 1}}"#;
        let toml = json_to_toml(json).unwrap();
        assert!(toml.contains("name = \"next\""));
        assert!(toml.contains("[nested]\nx = 1"));
        let back = toml_to_json(&toml).unwrap();
        let v: Value = serde_json::from_str(&back).unwrap();
        assert_eq!(v["name"], "next");
        assert_eq!(v["nested"]["x"], 1);
    }

    #[test]
    fn json_to_toml_rejects_null() {
        assert!(json_to_toml("{\"a\": null}").is_err());
    }

    #[test]
    fn array_of_tables_roundtrip() {
        let json = r#"{"items": [{"id": 1}, {"id": 2}]}"#;
        let toml = json_to_toml(json).unwrap();
        assert!(toml.contains("[[items]]"));
        let back = toml_to_json(&toml).unwrap();
        let v: Value = serde_json::from_str(&back).unwrap();
        assert_eq!(v["items"][0]["id"], 1);
        assert_eq!(v["items"][1]["id"], 2);
    }
}
