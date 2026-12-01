//! JWT 解码：拆 header / payload，base64url 解码并格式化 JSON；
//! 附带时间声明（exp / iat / nbf）的可读时间与过期判定。
//!
//! **只解码，不验证签名**（验证需要密钥，工具面板明确提示）。

use base64::Engine;
use serde_json::Value;

use crate::timestamp::unix_to_iso;

#[derive(Debug, Clone, PartialEq)]
pub struct JwtInfo {
    pub header: Value,
    pub payload: Value,
    pub header_json: String,
    pub payload_json: String,
    /// 签名段长度（字节，base64url 原文）。
    pub signature_len: usize,
    /// 时间声明报告行。
    pub time_notes: Vec<String>,
}

/// 解码 JWT（JWS 三段式）。不验证签名。
pub fn decode(token: &str) -> Result<JwtInfo, String> {
    let token = token.trim();
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 3 {
        return Err(format!(
            "JWT 应为三段（header.payload.signature），当前 {} 段",
            parts.len()
        ));
    }
    let header = decode_segment(parts[0]).map_err(|err| format!("header 解码失败：{err}"))?;
    let payload = decode_segment(parts[1]).map_err(|err| format!("payload 解码失败：{err}"))?;
    let header_json = serde_json::to_string_pretty(&header).map_err(|err| err.to_string())?;
    let payload_json = serde_json::to_string_pretty(&payload).map_err(|err| err.to_string())?;
    let time_notes = time_notes(&payload);
    Ok(JwtInfo {
        header,
        payload,
        header_json,
        payload_json,
        signature_len: parts[2].len(),
        time_notes,
    })
}

fn decode_segment(segment: &str) -> Result<Value, String> {
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(segment.as_bytes())
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(segment.as_bytes()))
        .map_err(|err| err.to_string())?;
    let text = String::from_utf8(bytes).map_err(|_| "段内容不是 UTF-8 文本".to_string())?;
    serde_json::from_str(&text).map_err(|err| err.to_string())
}

fn time_notes(payload: &Value) -> Vec<String> {
    let now = crate::timestamp::now_unix();
    let mut notes = Vec::new();
    for (key, label) in [("iat", "签发"), ("nbf", "生效"), ("exp", "过期")] {
        let Some(value) = payload.get(key).and_then(Value::as_i64) else {
            continue;
        };
        let iso = unix_to_iso(value);
        let delta = value - now;
        let relative = if delta >= 0 {
            format!("{delta} 秒后")
        } else {
            format!("{} 秒前", -delta)
        };
        notes.push(format!("{label} {key}: {iso}（{relative}）"));
    }
    if let Some(exp) = payload.get("exp").and_then(Value::as_i64) {
        let status = if exp < now { "已过期" } else { "未过期" };
        notes.push(format!("状态：{status}"));
    }
    notes
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 用标准库手工构造一个 HS256 JWT（签名段随便填）。
    fn make_token(header: &str, payload: &str) -> String {
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let h = URL_SAFE_NO_PAD.encode(header.as_bytes());
        let p = URL_SAFE_NO_PAD.encode(payload.as_bytes());
        format!("{h}.{p}.c2lnbmF0dXJl")
    }

    #[test]
    fn decodes_header_and_payload() {
        let token = make_token(
            r#"{"alg":"HS256","typ":"JWT"}"#,
            r#"{"sub":"1234567890","name":"张三","admin":true}"#,
        );
        let info = decode(&token).unwrap();
        assert_eq!(info.header["alg"], "HS256");
        assert_eq!(info.payload["name"], "张三");
        assert_eq!(info.payload["admin"], true);
        assert!(info.header_json.contains("\"alg\""));
        assert!(info.payload_json.contains("张三"));
        assert_eq!(info.signature_len, "c2lnbmF0dXJl".len());
    }

    #[test]
    fn reports_expiry_claims() {
        let token = make_token(
            r#"{"alg":"none"}"#,
            r#"{"iat":1700000000,"exp":9999999999,"sub":"x"}"#,
        );
        let info = decode(&token).unwrap();
        assert!(info.time_notes.iter().any(|n| n.contains("签发 iat")));
        assert!(info.time_notes.iter().any(|n| n.contains("过期 exp")));
        assert!(info.time_notes.iter().any(|n| n.contains("未过期")));

        let expired = make_token(r#"{"alg":"none"}"#, r#"{"exp":1}"#);
        let info = decode(&expired).unwrap();
        assert!(info.time_notes.iter().any(|n| n.contains("已过期")));
    }

    #[test]
    fn rejects_malformed_tokens() {
        assert!(decode("only.two").is_err());
        assert!(decode("a.b.c.d").is_err());
        assert!(decode("!!!.???.***").is_err());
        // payload 不是 JSON
        let token = make_token(r#"{"alg":"none"}"#, "not json");
        assert!(decode(&token).is_err());
    }
}
