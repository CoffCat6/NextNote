//! Cron 表达式解析与未来运行时间（基于 croner，UTC）。
//!
//! 支持 5 段（分 时 日 月 周）与 6 段（秒 分 时 日 月 周）表达式；
//! 返回接下来的若干个运行时刻（RFC3339，UTC）。

use chrono::{DateTime, Utc};
use croner::Cron;

/// 解析表达式并返回未来 `count` 次运行时间（RFC3339）。
///
/// `from` 用于测试注入；生产用 [`next_runs`] 从当前 UTC 时间算。
pub fn next_runs_from(
    expr: &str,
    count: usize,
    from: DateTime<Utc>,
) -> Result<Vec<String>, String> {
    let count = count.clamp(1, 50);
    let mut builder = Cron::new(expr.trim());
    builder.with_seconds_optional();
    let cron = builder
        .parse()
        .map_err(|err| format!("Cron 解析失败：{err}"))?;
    let mut cursor = from;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let next = cron
            .find_next_occurrence(&cursor, false)
            .map_err(|err| format!("没有可计算的运行时间：{err}"))?;
        out.push(next.to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
        cursor = next;
    }
    Ok(out)
}

/// 从当前时间起计算未来 `count` 次运行时间。
pub fn next_runs(expr: &str, count: usize) -> Result<Vec<String>, String> {
    next_runs_from(expr, count, Utc::now())
}

/// 表达式是否可解析。
pub fn validate(expr: &str) -> Result<(), String> {
    let mut builder = Cron::new(expr.trim());
    builder.with_seconds_optional();
    builder
        .parse()
        .map(|_| ())
        .map_err(|err| format!("Cron 解析失败：{err}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn fixed() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap()
    }

    #[test]
    fn every_minute_advances_one_minute() {
        let runs = next_runs_from("* * * * *", 3, fixed()).unwrap();
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[0], "2026-12-01T00:01:00Z");
        assert_eq!(runs[1], "2026-12-01T00:02:00Z");
        assert_eq!(runs[2], "2026-12-01T00:03:00Z");
    }

    #[test]
    fn daily_midnight() {
        let runs = next_runs_from("0 0 * * *", 2, fixed()).unwrap();
        assert_eq!(runs[0], "2026-12-02T00:00:00Z");
        assert_eq!(runs[1], "2026-12-03T00:00:00Z");
    }

    #[test]
    fn weekdays_and_six_field_seconds() {
        // 每周一 09:30 UTC（2026-12-01 是周二）
        let runs = next_runs_from("30 9 * * MON", 1, fixed()).unwrap();
        assert_eq!(runs[0], "2026-12-07T09:30:00Z");
        // 6 段：每 15 秒
        let runs = next_runs_from("*/15 * * * * *", 2, fixed()).unwrap();
        assert_eq!(runs[0], "2026-12-01T00:00:15Z");
        assert_eq!(runs[1], "2026-12-01T00:00:30Z");
    }

    #[test]
    fn invalid_expression_reports_error() {
        assert!(validate("* * * *").is_err());
        assert!(validate("not cron").is_err());
        assert!(validate("0 0 * * *").is_ok());
        assert!(validate("61 * * * *").is_err(), "分钟 61 越界");
    }
}
