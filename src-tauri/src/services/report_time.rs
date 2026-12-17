//! 上报时间的取值：三条入库路径（下载单条、批量补下载、本地导入）共用。

use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};

use crate::models::log_entry::LogEntry;

/// 推断一次上报的时间，统一存成 RFC 3339（UTC）。
///
/// 按可靠性依次取：
/// 1. 关联 Issue 的创建时间——服务端时间，带时区，不受玩家设备时钟影响
/// 2. 日志包顶层的 `timestamp`——客户端打包上报的时刻，同样是 ISO 8601
/// 3. 最后一条日志的时间——离上报最近的一条记录
///
/// 都拿不到才退回 `fallback`（调用方传入的当前时间，与 downloaded_at 相同）。
pub fn resolve(
    issue_created_at: Option<&str>,
    reported_at: Option<&str>,
    entries: &[LogEntry],
    fallback: &str,
) -> String {
    for candidate in [issue_created_at, reported_at].into_iter().flatten() {
        if let Ok(t) = DateTime::parse_from_rfc3339(candidate.trim()) {
            return t.with_timezone(&Utc).to_rfc3339();
        }
    }
    if let Some(t) = entries
        .last()
        .and_then(|e| normalize_entry_timestamp(&e.timestamp))
    {
        return t;
    }
    fallback.to_string()
}

/// 把一条日志的时间戳规范成 RFC 3339（UTC），解析不了返回 None。
///
/// 带 ISO 8601 的直接换算；客户端落盘日志是设备本地时间且不带时区，
/// 按本机时区解释——与前端 `new Date()` 渲染时间线的口径一致，
/// 界面最终显示的仍是设备上的墙上时间。
fn normalize_entry_timestamp(ts: &str) -> Option<String> {
    let ts = ts.trim();
    if let Ok(t) = DateTime::parse_from_rfc3339(ts) {
        return Some(t.with_timezone(&Utc).to_rfc3339());
    }
    // "2026-10-05 12:00:10" 与 "2026-08-09T10:30:20.364" 两种写法
    let naive =
        NaiveDateTime::parse_from_str(&ts.replace(' ', "T"), "%Y-%m-%dT%H:%M:%S%.f").ok()?;
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|t| t.with_timezone(&Utc).to_rfc3339())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::log_entry::LogLevel;

    fn entry(ts: &str) -> LogEntry {
        LogEntry {
            timestamp: ts.to_string(),
            level: LogLevel::Info,
            tag: "t".to_string(),
            message: "m".to_string(),
            data: None,
        }
    }

    /// Issue 创建时间最可靠，优先于 exportedAt 和日志时间
    #[test]
    fn prefers_issue_created_at() {
        let t = resolve(
            Some("2026-10-05T12:00:10Z"),
            Some("2026-10-04T00:00:00Z"),
            &[entry("2026-01-01T00:00:00Z")],
            "fallback",
        );
        assert_eq!(t, "2026-10-05T12:00:10+00:00");
    }

    /// 没有 Issue 时间时依次退到日志包的上报时刻、最后一条日志
    #[test]
    fn falls_back_in_order() {
        let entries = [entry("2026-10-04 23:59:59"), entry("2026-10-05 12:00:10")];
        assert_eq!(
            resolve(None, Some("2026-09-02T23:18:22.114Z"), &entries, "fallback"),
            "2026-09-02T23:18:22.114+00:00"
        );
        // Issue 时间格式异常时不被它挡住，继续看日志包的上报时刻
        assert_eq!(
            resolve(
                Some("bad"),
                Some("2026-09-02T23:18:22.114Z"),
                &entries,
                "fallback"
            ),
            "2026-09-02T23:18:22.114+00:00"
        );
        let expected = Local
            .with_ymd_and_hms(2026, 10, 5, 12, 0, 10)
            .earliest()
            .unwrap()
            .with_timezone(&Utc)
            .to_rfc3339();
        assert_eq!(resolve(None, None, &entries, "fallback"), expected);
    }

    /// 不带时区的日志时间按本机时区解释：存成 UTC 后再按本机时区显示，墙上时间不变
    #[test]
    fn naive_entry_time_keeps_device_wall_clock() {
        let t = resolve(None, None, &[entry("2026-10-05 12:00:10")], "fallback");
        let back = DateTime::parse_from_rfc3339(&t)
            .unwrap()
            .with_timezone(&Local);
        assert_eq!(
            back.format("%Y-%m-%d %H:%M:%S").to_string(),
            "2026-10-05 12:00:10"
        );
    }

    /// 带毫秒的 hlog 文本时间戳同样可解析
    #[test]
    fn parses_milliseconds() {
        let t = resolve(None, None, &[entry("2026-08-09T10:30:20.364")], "fallback");
        let back = DateTime::parse_from_rfc3339(&t)
            .unwrap()
            .with_timezone(&Local);
        assert_eq!(back.format("%H:%M:%S%.3f").to_string(), "10:30:20.364");
    }

    /// 带偏移量的 ISO 时间换算到 UTC
    #[test]
    fn iso_entry_with_offset_converted() {
        assert_eq!(
            resolve(None, None, &[entry("2026-10-05T20:00:10+08:00")], "x"),
            "2026-10-05T12:00:10+00:00"
        );
    }

    /// 全部解析不了时退回调用方给的当前时间
    #[test]
    fn unparseable_everything_uses_fallback() {
        assert_eq!(
            resolve(None, None, &[entry("t")], "2026-12-17T00:00:00+00:00"),
            "2026-12-17T00:00:00+00:00"
        );
        assert_eq!(resolve(None, None, &[], "now"), "now");
    }
}
