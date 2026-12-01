//! 时间戳转换：Unix 秒 / 毫秒 ↔ ISO8601（UTC），本地时区不做（纯 std 无
//! 时区数据库）；双向转换 + 当前时间。日期算法用 Howard Hinnant 的
//! civil_from_days（chrono 同源算法，无依赖）。

/// 当前 Unix 时间（秒）。
pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 当前 Unix 时间（毫秒）。
pub fn now_unix_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Unix 秒 → ISO8601（UTC，`YYYY-MM-DDTHH:MM:SSZ`）。
///
/// 负时间戳（1970 前）同样支持；范围在 ±2.9 万亿年之外会饱和。
pub fn unix_to_iso(unix: i64) -> String {
    let days = unix.div_euclid(86400);
    let secs = unix.rem_euclid(86400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        year,
        month,
        day,
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

/// Unix 毫秒 → ISO8601（UTC，带毫秒）。
pub fn unix_millis_to_iso(millis: i64) -> String {
    let base = unix_to_iso(millis.div_euclid(1000));
    let ms = millis.rem_euclid(1000);
    format!("{}.{:03}Z", base.trim_end_matches('Z'), ms)
}

/// ISO8601（`YYYY-MM-DDTHH:MM:SS[.fff][Z]`，空格代替 T 亦可）→ Unix 秒。
///
/// 不接受时区偏移（本地时间会误导），必须显式 Z 或无后缀（视为 UTC）。
pub fn iso_to_unix(iso: &str) -> Result<i64, String> {
    let text = iso.trim();
    let body = text.strip_suffix('Z').unwrap_or(text);
    let (date, time) = body
        .split_once(['T', ' '])
        .ok_or_else(|| "缺少时间部分（需要 T 或空格）".to_string())?;
    let date: Vec<&str> = date.split('-').collect();
    if date.len() != 3 {
        return Err("日期应为 YYYY-MM-DD".to_string());
    }
    let year: i64 = date[0].parse().map_err(|_| "年份无效".to_string())?;
    let month: i64 = date[1].parse().map_err(|_| "月份无效".to_string())?;
    let day: i64 = date[2].parse().map_err(|_| "日期无效".to_string())?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return Err("月 / 日超出范围".to_string());
    }
    // 时间部分：HH:MM:SS[.fff] 或 HH:MM
    let parts: Vec<&str> = time.split(':').collect();
    if parts.len() < 2 || parts.len() > 3 {
        return Err("时间应为 HH:MM 或 HH:MM:SS".to_string());
    }
    let hour: i64 = parts[0].parse().map_err(|_| "小时无效".to_string())?;
    let minute: i64 = parts[1].parse().map_err(|_| "分钟无效".to_string())?;
    let second: i64 = if parts.len() == 3 {
        let sec = parts[2];
        let whole = sec.split('.').next().unwrap_or(sec);
        whole.parse().map_err(|_| "秒无效".to_string())?
    } else {
        0
    };
    if !(0..24).contains(&hour) || !(0..60).contains(&minute) || !(0..=60).contains(&second) {
        return Err("时 / 分 / 秒超出范围".to_string());
    }
    let days = days_from_civil(year, month, day);
    Ok(days * 86400 + hour * 3600 + minute * 60 + second)
}

/// ISO8601 → Unix 毫秒（带毫秒精度）。
pub fn iso_to_unix_millis(iso: &str) -> Result<i64, String> {
    let seconds = iso_to_unix(iso)?;
    let text = iso.trim();
    let body = text.strip_suffix('Z').unwrap_or(text);
    let millis = body
        .rsplit_once(':')
        .and_then(|(_, sec)| sec.split_once('.'))
        .and_then(|(_, frac)| {
            let frac = &frac[..frac.len().min(3)];
            let padded = format!("{frac:0<3}");
            padded.parse::<i64>().ok()
        })
        .unwrap_or(0);
    Ok(seconds * 1000 + millis)
}

/// 天数 → 公历（civil_from_days，Hinnant 算法；负年号表示公元前）。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097); // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// 公历 → 天数（days_from_civil，Hinnant 算法）。
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_to_iso_known_moments() {
        assert_eq!(unix_to_iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(unix_to_iso(1), "1970-01-01T00:00:01Z");
        assert_eq!(unix_to_iso(86_400), "1970-01-02T00:00:00Z");
        // 2026-12-01 00:00:00 UTC
        assert_eq!(unix_to_iso(1_796_083_200), "2026-12-01T00:00:00Z");
        // 闰日：2024-02-29
        assert_eq!(unix_to_iso(1_709_164_800), "2024-02-29T00:00:00Z");
        // 负时间戳（1969-12-31）
        assert_eq!(unix_to_iso(-1), "1969-12-31T23:59:59Z");
        assert_eq!(unix_to_iso(-86400), "1969-12-31T00:00:00Z");
    }

    #[test]
    fn millis_roundtrip() {
        let iso = unix_millis_to_iso(1_796_083_200_123);
        assert_eq!(iso, "2026-12-01T00:00:00.123Z");
        assert_eq!(iso_to_unix_millis(&iso).unwrap(), 1_796_083_200_123);
    }

    #[test]
    fn iso_to_unix_accepts_formats() {
        assert_eq!(iso_to_unix("1970-01-01T00:00:00Z").unwrap(), 0);
        assert_eq!(iso_to_unix("1970-01-01 00:00:00").unwrap(), 0);
        assert_eq!(iso_to_unix("2026-12-01T00:00:00Z").unwrap(), 1_796_083_200);
        assert_eq!(
            iso_to_unix("2026-12-01T12:34").unwrap(),
            1_796_083_200 + 45_240
        );
        // 毫秒被截断到秒
        assert_eq!(iso_to_unix("1970-01-01T00:00:00.999Z").unwrap(), 0);
    }

    #[test]
    fn iso_to_unix_rejects_bad_input() {
        assert!(iso_to_unix("").is_err());
        assert!(iso_to_unix("2026-12-01").is_err());
        assert!(iso_to_unix("2026-13-01T00:00:00Z").is_err());
        assert!(iso_to_unix("2026-12-32T00:00:00Z").is_err());
        assert!(iso_to_unix("2026-12-01T25:00:00Z").is_err());
        assert!(iso_to_unix("not a date").is_err());
    }

    #[test]
    fn full_roundtrip_random_days() {
        // 2000–2030 年间每天往返
        for day in (10_957..20_000).step_by(97) {
            let unix = day * 86400;
            let iso = unix_to_iso(unix);
            assert_eq!(iso_to_unix(&iso).unwrap(), unix, "roundtrip {iso}");
        }
    }
}
