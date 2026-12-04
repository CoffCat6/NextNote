//! nn-core：NextNote 文档模型层（纯逻辑，无 UI 依赖）。
//!
//! * [`TextDocument`] —— Rope 全文缓冲 + 行坐标派生 + 编辑日志
//! * [`line_ending`] —— 换行符检测 / 归一 / 还原（内存统一 LF）
//! * [`encoding`] —— 编码检测（BOM → UTF-8 校验 → chardetng 嗅探）与转码
//! * [`language`] —— 文件语言判定（扩展名 + 内容嗅探）

pub mod encoding;
pub mod indent;
pub mod language;
pub mod line_ending;
pub mod outline;
pub mod text_document;

pub use encoding::{
    DecodedText, EncodingId, decode, decode_with, encode, is_binary, is_binary_extension,
};
pub use indent::detect_indentation;
pub use language::{LANGUAGES, Language, PLAIN, detect_language};
pub use line_ending::{LineEnding, apply_line_ending, detect_line_ending, normalize_to_lf};
pub use outline::{
    MAX_ITEMS, OutlineItem, SymbolKind, indent_outline, outline, supports_symbols, symbol_outline,
};
pub use text_document::{EditLog, EditRecord, TextDocument};
