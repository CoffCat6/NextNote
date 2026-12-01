//! NextNote 开发小工具箱：纯逻辑，全部 headless 可测。
//!
//! 分层约定：本 crate 不依赖 GPUI / nn-ui；每个工具一个模块，
//! 输入输出均为纯数据。app 层的工具面板只做输入收集与结果展示。
//!
//! * [`json_tools`]：JSON 格式 / 压缩 / 校验（行列定位）/ JSON↔TOML
//! * [`codec`]：Base64 与 URL 百分号编解码（UTF-8 安全）
//! * [`hash`]：MD5 / SHA-1 / SHA-256 / CRC32
//! * [`uuid_tools`]：UUID v4 / v7 批量生成
//! * [`timestamp`]：Unix 秒 / 毫秒 ↔ ISO8601（UTC，纯 std 日期算法）
//! * [`regex_tester`]：正则测试（捕获组、行列定位）
//! * [`diff_tools`]：行级 diff 与 unified diff 文本

pub mod codec;
pub mod color;
pub mod cron_tools;
pub mod diff_tools;
pub mod hash;
pub mod json_tools;
pub mod jwt;
pub mod regex_tester;
pub mod timestamp;
pub mod uuid_tools;
pub mod yaml_tools;

pub use codec::{base64_decode, base64_encode, url_decode, url_encode};
pub use color::{ColorReport, Rgba, convert as convert_color};
pub use cron_tools::{next_runs, next_runs_from, validate as validate_cron};
pub use diff_tools::{DiffLine, DiffSummary, DiffTag, diff_lines, summarize, unified_diff};
pub use hash::{HashKind, hash_file, hash_file_all, hash_file_all_with_progress, hash_text};
pub use json_tools::{compact, format_pretty, json_to_toml, toml_to_json, validate};
pub use jwt::{JwtInfo, decode as decode_jwt};
pub use regex_tester::{MatchInfo, RegexReport, match_ranges, test_regex};
pub use timestamp::{
    iso_to_unix, iso_to_unix_millis, now_unix, now_unix_millis, unix_millis_to_iso, unix_to_iso,
};
pub use uuid_tools::{UuidVersion, generate, generate_batch};
pub use yaml_tools::{
    error_context as yaml_error_context, format as format_yaml, json_to_yaml,
    validate as validate_yaml, yaml_to_json,
};
