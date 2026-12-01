//! 编解码工具：Base64（UTF-8 安全）与 URL 百分号编解码。

use base64::Engine;

/// Base64 标准字母表编码（UTF-8 输入）。
pub fn base64_encode(text: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(text.as_bytes())
}

/// Base64 解码为 UTF-8 文本；非 UTF-8 输出会给出错误。
pub fn base64_decode(text: &str) -> Result<String, String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(text.trim().as_bytes())
        .map_err(|err| format!("无效的 Base64：{err}"))?;
    String::from_utf8(bytes).map_err(|_| "解码结果不是有效的 UTF-8 文本".to_string())
}

/// URL 百分号编码（UTF-8；字母数字与 `-_.~` 保留）。
pub fn url_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// URL 百分号解码（容忍大小写十六进制）。
pub fn url_decode(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text
                .get(i + 1..i + 3)
                .ok_or_else(|| "百分号后缺少两位十六进制".to_string())?;
            let value =
                u8::from_str_radix(hex, 16).map_err(|_| format!("无效的转义序列 %{hex}"))?;
            out.push(value);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "解码结果不是有效的 UTF-8 文本".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_roundtrip_utf8() {
        assert_eq!(base64_encode("hello"), "aGVsbG8=");
        let encoded = base64_encode("你好 world");
        assert_eq!(base64_decode(&encoded).unwrap(), "你好 world");
    }

    #[test]
    fn base64_rejects_invalid() {
        assert!(base64_decode("!!!").is_err());
        // 长度非 4 的倍数：STANDARD 引擎拒绝
        assert!(base64_decode("aGVsbG").is_err());
    }

    #[test]
    fn url_roundtrip() {
        assert_eq!(url_encode("a b/c?x=1&y=2"), "a%20b%2Fc%3Fx%3D1%26y%3D2");
        assert_eq!(url_encode("你好"), "%E4%BD%A0%E5%A5%BD");
        assert_eq!(url_decode("a%20b%2Fc").unwrap(), "a b/c");
        assert_eq!(
            url_decode("%e4%bd%a0%e5%a5%bd").unwrap(),
            "你好",
            "小写十六进制"
        );
        assert!(url_decode("%zz").is_err());
        assert!(url_decode("%e").is_err());
        // 保留字符不转义
        assert_eq!(url_encode("a-b_c.d~e"), "a-b_c.d~e");
        assert_eq!(url_decode("a-b_c.d~e").unwrap(), "a-b_c.d~e");
    }
}
