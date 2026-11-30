//! 换行模型（跨平台适配方案 §3.2，Batch 2）。
//!
//! 内存中文本统一为 LF（`\n`）单一模型——块解析、行高表、EditLog、
//! source_map 全链路只处理 LF；CRLF/CR 仅存在于 IO 边界：
//! 读入时 [`normalize_to_lf`] 归一，写出时按 [`detect_line_ending`]
//! 检测的主导换行经 [`apply_line_ending`] 还原（与 Typora 的
//! "保留文件既有换行风格"行为一致）。

/// 换行风格。`Lf` 为默认（新文件 / 无换行内容的文件）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LineEnding {
    /// `\n`（Unix / 内存模型）。
    #[default]
    Lf,
    /// `\r\n`（Windows）。
    Crlf,
    /// `\r`（经典 Mac，罕见但需兼容）。
    Cr,
}

impl LineEnding {
    /// 稳定 id（恢复快照 / 设置持久化用）。
    pub fn id(self) -> &'static str {
        match self {
            LineEnding::Lf => "lf",
            LineEnding::Crlf => "crlf",
            LineEnding::Cr => "cr",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "lf" => Some(LineEnding::Lf),
            "crlf" => Some(LineEnding::Crlf),
            "cr" => Some(LineEnding::Cr),
            _ => None,
        }
    }
}

/// 按主导换行检测文本风格；混合文件取出现次数最多者，无换行返回 `Lf`。
pub fn detect_line_ending(text: &str) -> LineEnding {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count() - crlf;
    let cr = text.matches('\r').count() - crlf;
    let mut best = (lf, LineEnding::Lf);
    if crlf > best.0 {
        best = (crlf, LineEnding::Crlf);
    }
    if cr > best.0 {
        best = (cr, LineEnding::Cr);
    }
    best.1
}

/// CRLF / 孤立 CR 统一归一为 LF；纯 LF 文本零拷贝返回引用形式时由调用方决定。
pub fn normalize_to_lf(text: &str) -> String {
    if !text.contains('\r') {
        return text.to_string();
    }
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// 按目标换行风格还原 LF 文本（写盘用）。
pub fn apply_line_ending(text: &str, eol: LineEnding) -> String {
    match eol {
        LineEnding::Lf => text.to_string(),
        LineEnding::Crlf => text.replace('\n', "\r\n"),
        LineEnding::Cr => text.replace('\n', "\r"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_dominant_ending() {
        assert_eq!(detect_line_ending("a\nb"), LineEnding::Lf);
        assert_eq!(detect_line_ending(""), LineEnding::Lf);
        assert_eq!(detect_line_ending("a\r\nb\r\nc"), LineEnding::Crlf);
        assert_eq!(detect_line_ending("a\rb\rc"), LineEnding::Cr);
        // 混合：取多数
        assert_eq!(detect_line_ending("a\r\nb\nc\r\nd\r\ne"), LineEnding::Crlf);
        assert_eq!(detect_line_ending("a\r\nb\nc\nd\ne"), LineEnding::Lf);
    }

    #[test]
    fn normalize_and_apply_roundtrip() {
        let crlf_text = "# 标题\r\n\r\n正文甲\r\n正文乙\r\n";
        assert_eq!(normalize_to_lf(crlf_text), "# 标题\n\n正文甲\n正文乙\n");
        assert_eq!(normalize_to_lf("a\rb\nc"), "a\nb\nc");
        // 纯 LF 零改动
        assert_eq!(normalize_to_lf("a\nb"), "a\nb");

        let normalized = normalize_to_lf(crlf_text);
        assert_eq!(apply_line_ending(&normalized, LineEnding::Crlf), crlf_text);
        assert_eq!(apply_line_ending(&normalized, LineEnding::Lf), normalized);
        assert_eq!(
            apply_line_ending(&normalized, LineEnding::Cr),
            "# 标题\r\r正文甲\r正文乙\r"
        );
    }
}

#[cfg(test)]
mod id_tests {
    use super::*;

    #[test]
    fn ids_roundtrip() {
        for eol in [LineEnding::Lf, LineEnding::Crlf, LineEnding::Cr] {
            assert_eq!(LineEnding::from_id(eol.id()), Some(eol));
        }
        assert_eq!(LineEnding::from_id("unknown"), None);
    }
}
