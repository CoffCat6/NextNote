//! 编码检测与转换（nextnote 新增能力，nextmd 没做过的部分）。
//!
//! 策略（计划书 §3.2）：
//! 1. BOM 优先——有 BOM 直接按对应编码，不做猜测；
//! 2. UTF-8 严格校验通过 → UTF-8（绝大多数现代文本文件）；
//! 3. 否则 `chardetng` 嗅探——GBK/Big5/Shift-JIS 等按置信度取最优；
//! 4. 解码报错时降级为 UTF-8 lossy（替换字符可见，不丢文件内容）。
//!
//! 二进制探测见 [`is_binary`]（NUL 字节启发式），与编码检测互补。

use encoding_rs::{BIG5, GBK, SHIFT_JIS, UTF_16BE, UTF_16LE, WINDOWS_1252};

/// 支持的编码集合（M1 范围；扩展时先加 `EncodingId` 与映射，再补测试）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodingId {
    Utf8,
    /// 带 BOM 的 UTF-8（解码等价 Utf8；转存时决定是否保留 BOM）。
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Gbk,
    Big5,
    ShiftJis,
    /// Latin-1 兜底（任何字节序列都合法，嗅探置信度最低时使用）。
    Latin1,
}

impl EncodingId {
    /// 设置面板可展示的规范名（与状态栏显示一致）。
    pub fn label(self) -> &'static str {
        match self {
            EncodingId::Utf8 | EncodingId::Utf8Bom => "UTF-8",
            EncodingId::Utf16Le => "UTF-16 LE",
            EncodingId::Utf16Be => "UTF-16 BE",
            EncodingId::Gbk => "GBK",
            EncodingId::Big5 => "Big5",
            EncodingId::ShiftJis => "Shift-JIS",
            EncodingId::Latin1 => "Latin-1",
        }
    }

    fn encoding_rs(self) -> &'static encoding_rs::Encoding {
        match self {
            EncodingId::Utf8 | EncodingId::Utf8Bom => encoding_rs::UTF_8,
            EncodingId::Utf16Le => UTF_16LE,
            EncodingId::Utf16Be => UTF_16BE,
            EncodingId::Gbk => GBK,
            EncodingId::Big5 => BIG5,
            EncodingId::ShiftJis => SHIFT_JIS,
            EncodingId::Latin1 => WINDOWS_1252,
        }
    }

    /// 稳定 id（设置 / 恢复快照持久化用，不随展示名变化）。
    pub fn id(self) -> &'static str {
        match self {
            EncodingId::Utf8 => "utf-8",
            EncodingId::Utf8Bom => "utf-8-bom",
            EncodingId::Utf16Le => "utf-16le",
            EncodingId::Utf16Be => "utf-16be",
            EncodingId::Gbk => "gbk",
            EncodingId::Big5 => "big5",
            EncodingId::ShiftJis => "shift-jis",
            EncodingId::Latin1 => "latin1",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "utf-8" => Some(EncodingId::Utf8),
            "utf-8-bom" => Some(EncodingId::Utf8Bom),
            "utf-16le" => Some(EncodingId::Utf16Le),
            "utf-16be" => Some(EncodingId::Utf16Be),
            "gbk" => Some(EncodingId::Gbk),
            "big5" => Some(EncodingId::Big5),
            "shift-jis" => Some(EncodingId::ShiftJis),
            "latin1" => Some(EncodingId::Latin1),
            _ => None,
        }
    }

    /// 手动编码选择菜单里的展示名（区分 UTF-8 与带 BOM 的 UTF-8）。
    pub fn picker_label(self) -> &'static str {
        match self {
            EncodingId::Utf8 => "UTF-8（无 BOM）",
            EncodingId::Utf8Bom => "UTF-8 with BOM",
            other => other.label(),
        }
    }

    /// 手动编码选择列表（含带 BOM 的 UTF-8）。
    pub const PICKER: [EncodingId; 8] = [
        EncodingId::Utf8,
        EncodingId::Utf8Bom,
        EncodingId::Utf16Le,
        EncodingId::Utf16Be,
        EncodingId::Gbk,
        EncodingId::Big5,
        EncodingId::ShiftJis,
        EncodingId::Latin1,
    ];

    /// 全部可选手动指定的编码（状态栏"以编码重载"菜单顺序）。
    pub const ALL: [EncodingId; 7] = [
        EncodingId::Utf8,
        EncodingId::Utf16Le,
        EncodingId::Utf16Be,
        EncodingId::Gbk,
        EncodingId::Big5,
        EncodingId::ShiftJis,
        EncodingId::Latin1,
    ];
}

/// 解码结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedText {
    /// 判定的编码（BOM 存在时精确，否则是嗅探结论）。
    pub encoding: EncodingId,
    /// 解码出的文本（**未做换行归一**，那是 line_ending 的职责）。
    pub text: String,
    /// 解码是否遇到非法字节（true 时 UI 应提示用户手动指定编码）。
    pub had_errors: bool,
}

/// 按**指定编码**解码（手动切换编码 / 恢复快照用）。
///
/// 带 BOM 的编码会跳过开头的 BOM；其余编码按原始字节解码。解码失败不 panic
/// （encoding_rs 的 lossy 行为），由 `had_errors` 提示用户。
pub fn decode_with(bytes: &[u8], encoding: EncodingId) -> DecodedText {
    let body = match encoding {
        EncodingId::Utf8 | EncodingId::Utf8Bom if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) => {
            &bytes[3..]
        }
        EncodingId::Utf16Le if bytes.starts_with(&[0xFF, 0xFE]) => &bytes[2..],
        EncodingId::Utf16Be if bytes.starts_with(&[0xFE, 0xFF]) => &bytes[2..],
        _ => bytes,
    };
    let (text, _, had_errors) = encoding.encoding_rs().decode(body);
    DecodedText {
        encoding,
        text: text.into_owned(),
        had_errors,
    }
}

/// 按上文策略解码字节流。
pub fn decode(bytes: &[u8]) -> DecodedText {
    // 1) BOM 优先
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let (text, _, had_errors) = encoding_rs::UTF_8.decode(&bytes[3..]);
        return DecodedText {
            encoding: EncodingId::Utf8Bom,
            text: text.into_owned(),
            had_errors,
        };
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (text, _, had_errors) = UTF_16LE.decode(&bytes[2..]);
        return DecodedText {
            encoding: EncodingId::Utf16Le,
            text: text.into_owned(),
            had_errors,
        };
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (text, _, had_errors) = UTF_16BE.decode(&bytes[2..]);
        return DecodedText {
            encoding: EncodingId::Utf16Be,
            text: text.into_owned(),
            had_errors,
        };
    }
    // 2) UTF-8 严格校验（encoding_rs 的 UTF_8.decode 内部即严格校验 + lossy）
    let (text, _, had_errors) = encoding_rs::UTF_8.decode(bytes);
    if !had_errors {
        return DecodedText {
            encoding: EncodingId::Utf8,
            text: text.into_owned(),
            had_errors: false,
        };
    }
    // 3) chardetng 嗅探多字节候选（guess 恒返回最优猜测，采信前先验证）
    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(bytes, true);
    let detected = detector.guess(None, true);
    let candidate = match detected.name() {
        "GBK" => Some(EncodingId::Gbk),
        "Big5" => Some(EncodingId::Big5),
        "Shift_JIS" => Some(EncodingId::ShiftJis),
        _ => None,
    };
    if let Some(id) = candidate {
        // 无错解码才采信嗅探结果；有错说明猜错了，走 Latin-1 兜底
        let (decoded, _, decode_errors) = id.encoding_rs().decode(bytes);
        if !decode_errors {
            return DecodedText {
                encoding: id,
                text: decoded.into_owned(),
                had_errors: false,
            };
        }
    }
    // 4) Latin-1 兜底（WINDOWS_1252 对任意字节序列均无错误）
    let (text, _, had_errors) = WINDOWS_1252.decode(bytes);
    DecodedText {
        encoding: EncodingId::Latin1,
        text: text.into_owned(),
        had_errors,
    }
}

/// 按指定编码把文本编码为字节流。`bom` 仅对 UTF-8 有意义（写出 BOM 头）。
pub fn encode(text: &str, encoding: EncodingId, bom: bool) -> Vec<u8> {
    match encoding {
        EncodingId::Utf8 | EncodingId::Utf8Bom => {
            let mut out = Vec::with_capacity(text.len() + 3);
            if bom {
                out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            }
            out.extend_from_slice(text.as_bytes());
            out
        }
        // encoding_rs 刻意不支持 encode 到 UTF-16（encode 会退化为 UTF-8 输出），
        // UTF-16 需按 UTF-16 码元手工拼字节
        EncodingId::Utf16Le => {
            let mut out = Vec::with_capacity(text.len() * 2);
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            out
        }
        EncodingId::Utf16Be => {
            let mut out = Vec::with_capacity(text.len() * 2);
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_be_bytes());
            }
            out
        }
        _ => {
            let (bytes, _, _) = encoding.encoding_rs().encode(text);
            bytes.into_owned()
        }
    }
}

/// 二进制文件启发式：前 8 KiB 出现 NUL 字节即视为二进制。
/// （与编辑器约定一致：二进制只读提示，不进文本缓冲。）
pub fn is_binary(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(8192)];
    head.contains(&0)
}

/// 常见图片 / 二进制扩展名：直接拒绝以文本打开，避免把巨量不可读字节
/// 当成超长行送进整形与高亮（会导致界面卡死）。
///
/// 只按扩展名判定（大小写不敏感）；`.svg` 是文本，**不**在此列。
pub fn is_binary_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        // 图片
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "ico" | "tif" | "tiff" | "heic"
            | "heif" | "avif" | "psd" | "raw"
            // 音视频
            | "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac"
            | "mp4" | "m4v" | "mov" | "avi" | "mkv" | "webm" | "wmv" | "flv"
            // 压缩 / 归档 / 可执行 / 库
            | "zip" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "7z" | "rar" | "tar"
            | "exe" | "dll" | "so" | "dylib" | "a" | "o" | "obj" | "bin" | "class"
            | "jar" | "wasm" | "pyc" | "pyd" | "deb" | "rpm" | "appimage" | "dmg"
            | "iso" | "apk" | "msi"
            // 字体 / 文档
            | "ttf" | "otf" | "woff" | "woff2" | "eot"
            | "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx"
            | "sqlite" | "db"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_bom_variants() {
        let utf8_bom = decode(&[0xEF, 0xBB, 0xBF, b'a', b'b']);
        assert_eq!(utf8_bom.encoding, EncodingId::Utf8Bom);
        assert_eq!(utf8_bom.text, "ab");

        let utf16le = decode(&[0xFF, 0xFE, 0x41, 0x00, 0x42, 0x00]);
        assert_eq!(utf16le.encoding, EncodingId::Utf16Le);
        assert_eq!(utf16le.text, "AB");
        assert!(!utf16le.had_errors);

        let utf16be = decode(&[0xFE, 0xFF, 0x00, 0x41, 0x00, 0x42]);
        assert_eq!(utf16be.encoding, EncodingId::Utf16Be);
        assert_eq!(utf16be.text, "AB");
    }

    #[test]
    fn plain_utf8_passes_strict_validation() {
        let text = "# 标题\n正文 English mixed\n";
        let decoded = decode(text.as_bytes());
        assert_eq!(decoded.encoding, EncodingId::Utf8);
        assert_eq!(decoded.text, text);
        assert!(!decoded.had_errors);
    }

    #[test]
    fn detects_gbk_chinese_text() {
        // "中文测试，编码检测" 编码为 GBK（UTF-8 非法字节触发嗅探）
        let (encoded, _, _) = GBK.encode("中文测试，编码检测");
        let decoded = decode(&encoded);
        assert_eq!(decoded.encoding, EncodingId::Gbk, "实际判定: {:?}", decoded);
        assert_eq!(decoded.text, "中文测试，编码检测");
        assert!(!decoded.had_errors);
    }

    #[test]
    fn detects_big5_traditional_chinese() {
        // 繁体中文文本走 Big5 嗅探（选一段 Big5 与 GBK 可区分的句子）
        let (encoded, _, _) = BIG5.encode("繁體字集測試，倉頡輸入");
        let decoded = decode(&encoded);
        assert_eq!(
            decoded.encoding,
            EncodingId::Big5,
            "实际判定: {:?}",
            decoded
        );
        assert_eq!(decoded.text, "繁體字集測試，倉頡輸入");
    }

    #[test]
    fn encode_roundtrip_for_all_encodings() {
        // 每个编码用各自字符覆盖范围内的样本；GBK/Big5 等把无法映射的字符
        // 按 WHATWG 规范写成数字实体，属标准行为而非 bug
        let samples = [
            (EncodingId::Utf8, "nextnote 编碼測試 roundtrip\n"),
            (EncodingId::Utf16Le, "nextnote 编碼測試 roundtrip\n"),
            (EncodingId::Utf16Be, "nextnote 编碼測試 roundtrip\n"),
            (EncodingId::Gbk, "nextnote 编码测试\n"),
            (EncodingId::Big5, "nextnote 編碼測試\n"),
            (EncodingId::ShiftJis, "nextnote 文字コード\n"),
            // 纯 ASCII 是 UTF-8 与 Latin-1 的公共子集，检测判 UTF-8 属正确行为；
            // 用高位字节样本验证 Latin-1 通道（é = 0xE9）
            (EncodingId::Latin1, "café au lait\n"),
        ];
        for (id, sample) in samples {
            let mut bytes = encode(sample, id, false);
            // 无 BOM 的 UTF-16 字节流是合法 UTF-8（ASCII 位含 NUL），
            // 检测天然歧义——写盘必须带 BOM 才能可靠回读
            if id == EncodingId::Utf16Le {
                bytes.splice(..0, [0xFF, 0xFE].iter().copied());
            }
            if id == EncodingId::Utf16Be {
                bytes.splice(..0, [0xFE, 0xFF].iter().copied());
            }
            let decoded = decode(&bytes);
            assert_eq!(
                decoded.encoding,
                id,
                "{} 回读编码不符: {:?}",
                id.label(),
                decoded
            );
            assert_eq!(decoded.text, sample, "{} 回读文本不符", id.label());
        }
    }

    #[test]
    fn utf8_bom_write_and_read_back() {
        let bytes = encode("内容", EncodingId::Utf8, true);
        assert_eq!(&bytes[..3], &[0xEF, 0xBB, 0xBF]);
        assert_eq!(decode(&bytes).encoding, EncodingId::Utf8Bom);
    }

    #[test]
    fn binary_detection() {
        assert!(!is_binary(b"plain text file\n"));
        assert!(is_binary(&[b'a', 0, b'b']));
        assert!(!is_binary(&[]));
    }

    #[test]
    fn binary_extension_guard() {
        for ext in [
            "jpg", "JPG", "jpeg", "png", "gif", "pdf", "zip", "ttf", "mp4", "exe",
        ] {
            assert!(is_binary_extension(ext), "{ext} 应识别为二进制扩展名");
        }
        for ext in ["rs", "txt", "md", "svg", "json", "toml", "html", "yml"] {
            assert!(!is_binary_extension(ext), "{ext} 是文本扩展名，不应拒绝");
        }
    }
}

#[cfg(test)]
mod api_tests {
    use super::*;

    #[test]
    fn ids_and_picker_labels_are_stable() {
        for encoding in EncodingId::PICKER {
            assert_eq!(EncodingId::from_id(encoding.id()), Some(encoding));
        }
        assert_eq!(EncodingId::from_id("no-such"), None);
        assert_ne!(
            EncodingId::Utf8.picker_label(),
            EncodingId::Utf8Bom.picker_label(),
            "选择菜单必须区分 BOM"
        );
        assert_eq!(EncodingId::Utf8.label(), EncodingId::Utf8Bom.label());
    }

    #[test]
    fn decode_with_forces_the_requested_encoding() {
        // "中文" 的 GBK 字节
        let gbk: &[u8] = &[0xD6, 0xD0, 0xCE, 0xC4];
        let decoded = decode_with(gbk, EncodingId::Gbk);
        assert_eq!(decoded.text, "中文");
        assert_eq!(decoded.encoding, EncodingId::Gbk);
        assert!(!decoded.had_errors);

        // 强制按 UTF-8 解码同样的字节：非法字节应被标记（lossy）
        let wrong = decode_with(gbk, EncodingId::Utf8);
        assert!(wrong.had_errors);

        // UTF-16 LE + BOM：跳过 BOM
        let mut utf16 = vec![0xFF, 0xFE];
        for unit in "hi".encode_utf16() {
            utf16.extend_from_slice(&unit.to_le_bytes());
        }
        let decoded = decode_with(&utf16, EncodingId::Utf16Le);
        assert_eq!(decoded.text, "hi");
        // 带 BOM 的 UTF-8 被正确剥离
        let bom = b"\xEF\xBB\xBFhi";
        assert_eq!(decode_with(bom, EncodingId::Utf8Bom).text, "hi");
        assert_eq!(decode_with(bom, EncodingId::Utf8).text, "hi");
    }
}
