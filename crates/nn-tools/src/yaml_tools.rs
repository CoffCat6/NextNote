//! YAML 工具：校验 / 格式化 / 转 JSON。

use serde_json::Value;

/// 校验 YAML；错误带 1 起行列（若解析器提供）。
pub fn validate(text: &str) -> Result<(), (String, Option<usize>, Option<usize>)> {
    match serde_yaml::from_str::<serde_yaml::Value>(text) {
        Ok(_) => Ok(()),
        Err(err) => {
            let location = err.location();
            let line = location.as_ref().map(|loc| loc.line());
            let column = location.as_ref().map(|loc| loc.column());
            Err((err.to_string(), line, column))
        }
    }
}

/// 格式化（解析后按 serde_yaml 默认风格重新输出）。
pub fn format(text: &str) -> Result<String, String> {
    let value: serde_yaml::Value = serde_yaml::from_str(text).map_err(|err| err.to_string())?;
    serde_yaml::to_string(&value).map_err(|err| err.to_string())
}

/// YAML → JSON（美化）。非字符串键会转换为字符串。
pub fn yaml_to_json(text: &str) -> Result<String, String> {
    let value: serde_yaml::Value = serde_yaml::from_str(text).map_err(|err| err.to_string())?;
    let json = yaml_to_json_value(&value);
    serde_json::to_string_pretty(&json).map_err(|err| err.to_string())
}

/// JSON → YAML（美化）。
pub fn json_to_yaml(text: &str) -> Result<String, String> {
    let value: Value = serde_json::from_str(text).map_err(|err| err.to_string())?;
    let yaml = json_value_to_yaml(&value);
    serde_yaml::to_string(&yaml).map_err(|err| err.to_string())
}

fn yaml_to_json_value(value: &serde_yaml::Value) -> Value {
    match value {
        serde_yaml::Value::Null => Value::Null,
        serde_yaml::Value::Bool(b) => Value::Bool(*b),
        serde_yaml::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Number(i.into())
            } else if let Some(u) = n.as_u64() {
                Value::Number(u.into())
            } else if let Some(f) = n.as_f64() {
                serde_json::Number::from_f64(f)
                    .map(Value::Number)
                    .unwrap_or(Value::Null)
            } else {
                Value::Null
            }
        }
        serde_yaml::Value::String(s) => Value::String(s.clone()),
        serde_yaml::Value::Sequence(items) => {
            Value::Array(items.iter().map(yaml_to_json_value).collect())
        }
        serde_yaml::Value::Mapping(map) => {
            let mut out = serde_json::Map::new();
            for (key, val) in map {
                let key = yaml_key_to_string(key);
                out.insert(key, yaml_to_json_value(val));
            }
            Value::Object(out)
        }
        serde_yaml::Value::Tagged(tagged) => yaml_to_json_value(&tagged.value),
    }
}

fn yaml_key_to_string(key: &serde_yaml::Value) -> String {
    match key {
        serde_yaml::Value::String(s) => s.clone(),
        serde_yaml::Value::Number(n) => n.to_string(),
        serde_yaml::Value::Bool(b) => b.to_string(),
        other => format!("{other:?}"),
    }
}

fn json_value_to_yaml(value: &Value) -> serde_yaml::Value {
    match value {
        Value::Null => serde_yaml::Value::Null,
        Value::Bool(b) => serde_yaml::Value::Bool(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                serde_yaml::Value::Number(serde_yaml::Number::from(i))
            } else if let Some(u) = n.as_u64() {
                serde_yaml::Value::Number(serde_yaml::Number::from(u))
            } else if let Some(f) = n.as_f64() {
                serde_yaml::Value::Number(serde_yaml::Number::from(f))
            } else {
                serde_yaml::Value::Null
            }
        }
        Value::String(s) => serde_yaml::Value::String(s.clone()),
        Value::Array(items) => {
            serde_yaml::Value::Sequence(items.iter().map(json_value_to_yaml).collect())
        }
        Value::Object(map) => {
            let mut out = serde_yaml::Mapping::new();
            for (key, val) in map {
                out.insert(
                    serde_yaml::Value::String(key.clone()),
                    json_value_to_yaml(val),
                );
            }
            serde_yaml::Value::Mapping(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_yaml_with_position() {
        assert!(validate("name: next\nversion: 1\n").is_ok());
        let err = validate("name: [unclosed").unwrap_err();
        assert!(!err.0.is_empty());
        assert!(err.1.is_some(), "应给出行号");
    }

    #[test]
    fn formats_yaml() {
        let formatted = format("a:   1\nb: [1,2]\n").unwrap();
        assert!(formatted.contains("a: 1"));
        assert!(formatted.contains("b:"));
        // 幂等
        assert_eq!(format(&formatted).unwrap(), formatted);
    }

    #[test]
    fn yaml_json_roundtrip() {
        let yaml = "name: next\nitems:\n  - id: 1\n    ok: true\n";
        let json = yaml_to_json(yaml).unwrap();
        let value: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["name"], "next");
        assert_eq!(value["items"][0]["id"], 1);
        assert_eq!(value["items"][0]["ok"], true);

        let back = json_to_yaml(&json).unwrap();
        assert!(back.contains("name: next"));
        assert!(back.contains("ok: true"));
    }

    #[test]
    fn invalid_yaml_rejected() {
        assert!(format("[a: 1").is_err());
        assert!(yaml_to_json("{a: 1").is_err());
        assert!(json_to_yaml("{not json").is_err());
    }
}
