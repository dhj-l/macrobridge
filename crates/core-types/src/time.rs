//! 零外部依赖的 UTC ISO-8601 时间格式化（用于配置/日志/导入元数据时间戳，不参与引擎热路径计时）。

use std::time::{SystemTime, UNIX_EPOCH};

/// 将 Unix 秒格式化为 `YYYY-MM-DDTHH:MM:SSZ`。
pub fn format_iso8601_utc(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let secs_of_day = unix_secs % 86_400;
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// 当前系统时间的 UTC ISO-8601 字符串（冷路径使用）。
pub fn now_iso8601() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_iso8601_utc(secs)
}

/// Howard Hinnant civil-from-days 算法（输入自 1970-01-01 起的天数）。
fn civil_from_days(z: i64) -> (i64, u64, u64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_and_known_dates_format_correctly() {
        assert_eq!(format_iso8601_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_iso8601_utc(1_700_000_000), "2023-11-14T22:13:20Z");
        assert_eq!(format_iso8601_utc(1_782_691_200), "2026-06-29T00:00:00Z");
    }

    #[test]
    fn leap_day_is_handled() {
        // 2024-03-01 00:00:00 UTC 减 86400 秒 = 2024-02-29
        let mar1_2024 = 1_709_251_200u64;
        assert_eq!(format_iso8601_utc(mar1_2024), "2024-03-01T00:00:00Z");
        assert_eq!(
            format_iso8601_utc(mar1_2024 - 86_400),
            "2024-02-29T00:00:00Z"
        );
    }
}
