//! Turning stored rate-limit records into display text and warning levels.
use store::UsageRecord;

const WARN: f64 = 0.8;
const CRITICAL: f64 = 0.95;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Ok,
    Warn,
    Critical,
}

/// One window after accounting for resets that have already happened.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    pub fraction: f64,
    pub resets_in: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Effective {
    pub five_hour: Option<Window>,
    pub seven_day: Option<Window>,
    pub rejected: bool,
}

/// A window as the account reported it. Once its reset time has passed the reported number no
/// longer applies (the window started over), so it is dropped until the account is asked again.
pub fn window(fraction: Option<f64>, resets_at: Option<i64>, now: i64) -> Option<Window> {
    let f = fraction?;
    let resets_in = match resets_at {
        Some(t) if t <= now => return None,
        Some(t) => Some(t - now),
        None => None,
    };
    Some(Window {
        fraction: f,
        resets_in,
    })
}

/// The reset time to store after asking the account again: the one it gave, or, when that could
/// not be read, the one already known as long as it is still ahead (a window's end never moves).
pub fn keep_reset(new: Option<i64>, known: Option<i64>, now: i64) -> Option<i64> {
    new.or(known.filter(|t| *t > now))
}

/// True when a window the record knows a reset time for has reset since `asked` (unix seconds),
/// so the stored numbers are out of date.
pub fn reset_since(rec: &UsageRecord, asked: i64, now: i64) -> bool {
    [rec.five_hour_resets_at, rec.seven_day_resets_at]
        .into_iter()
        .flatten()
        .any(|t| t > asked && t <= now)
}

pub fn effective(rec: &UsageRecord, now: i64) -> Effective {
    let five_hour = window(rec.five_hour, rec.five_hour_resets_at, now);
    let seven_day = window(rec.seven_day, rec.seven_day_resets_at, now);
    // A stored "rejected" only counts while a nearly-full window is still active.
    let blocked = [five_hour, seven_day]
        .into_iter()
        .flatten()
        .any(|w| w.resets_in.is_some() && w.fraction >= 0.9);
    Effective {
        five_hour,
        seven_day,
        rejected: rec.status == "rejected" && blocked,
    }
}

impl Effective {
    /// Highest utilization across windows (0.0 when unknown).
    pub fn peak(&self) -> f64 {
        [self.five_hour, self.seven_day]
            .into_iter()
            .flatten()
            .map(|w| w.fraction)
            .fold(0.0, f64::max)
    }

    pub fn severity(&self) -> Severity {
        if self.rejected {
            Severity::Critical
        } else {
            level(self.peak())
        }
    }

    /// One line per limit window (and a note when requests are being refused), for the hover
    /// card on the usage figures and the `/usage` card.
    pub fn details(&self) -> String {
        let mut lines = vec![
            window_line("5-hour", self.five_hour),
            window_line("7-day", self.seven_day),
        ];
        if self.rejected {
            lines.push("Limit reached: new requests are refused until it resets.".into());
        }
        lines.join("\n")
    }

    /// "5h 15% (2h 10m) · 7d 84% (1d 5h)": use per window and the time until it resets.
    pub fn label(&self) -> String {
        let part = |w: Option<Window>| match w {
            Some(Window {
                fraction,
                resets_in: Some(s),
            }) => format!("{:.0}% ({})", fraction * 100.0, fmt_duration(s)),
            Some(w) => format!("{:.0}%", w.fraction * 100.0),
            None => "–".into(),
        };
        format!("5h {} · 7d {}", part(self.five_hour), part(self.seven_day))
    }

    /// "5h 15% · 7d 84%", where there is little room.
    pub fn short_label(&self) -> String {
        let bare = |w: Option<Window>| {
            w.map(|w| Window {
                resets_in: None,
                ..w
            })
        };
        Self {
            five_hour: bare(self.five_hour),
            seven_day: bare(self.seven_day),
            ..*self
        }
        .label()
    }

    /// The most-used window, for messages like "92% of the 5-hour limit".
    pub fn worst(&self) -> Option<(&'static str, Window)> {
        match (self.five_hour, self.seven_day) {
            (Some(a), Some(b)) if b.fraction > a.fraction => Some(("7-day", b)),
            (Some(a), _) => Some(("5-hour", a)),
            (None, Some(b)) => Some(("7-day", b)),
            (None, None) => None,
        }
    }
}

/// The warning level of one window's use.
pub fn level(fraction: f64) -> Severity {
    if fraction >= CRITICAL {
        Severity::Critical
    } else if fraction >= WARN {
        Severity::Warn
    } else {
        Severity::Ok
    }
}

/// "5-hour limit: 15% used, resets in 2h 10m".
pub fn window_line(kind: &str, w: Option<Window>) -> String {
    match w {
        Some(Window {
            fraction,
            resets_in: Some(s),
        }) => format!(
            "{kind} limit: {:.0}% used, resets in {}",
            fraction * 100.0,
            fmt_duration(s)
        ),
        Some(w) => format!("{kind} limit: {:.0}% used", w.fraction * 100.0),
        None => format!("{kind} limit: no current figure"),
    }
}

pub fn fmt_duration(secs: i64) -> String {
    let secs = secs.max(0);
    let (d, h, m) = (secs / 86_400, secs % 86_400 / 3_600, secs % 3_600 / 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m:02}m")
    } else {
        format!("{}m", m.max(1))
    }
}

/// "Updated just now", "Updated 5m ago".
pub fn updated_label(at: i64, now: i64) -> String {
    if now - at < 60 {
        "Updated just now".into()
    } else {
        format!("Updated {} ago", fmt_duration(now - at))
    }
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(five: f64, seven: f64, r5: i64, r7: i64, status: &str) -> UsageRecord {
        UsageRecord {
            account_id: 1,
            five_hour: Some(five),
            seven_day: Some(seven),
            five_hour_resets_at: Some(r5),
            seven_day_resets_at: Some(r7),
            status: status.into(),
        }
    }

    #[test]
    fn severity_thresholds() {
        let now = 1_000;
        assert_eq!(
            effective(&rec(0.1, 0.5, 2_000, 9_000, "allowed"), now).severity(),
            Severity::Ok
        );
        assert_eq!(
            effective(&rec(0.85, 0.5, 2_000, 9_000, "allowed"), now).severity(),
            Severity::Warn
        );
        assert_eq!(
            effective(&rec(0.96, 0.5, 2_000, 9_000, "allowed"), now).severity(),
            Severity::Critical
        );
        assert_eq!(
            effective(&rec(0.92, 0.5, 2_000, 9_000, "rejected"), now).severity(),
            Severity::Critical
        );
    }

    #[test]
    fn a_window_that_has_reset_no_longer_counts() {
        // The 5-hour window reset at 900: its 99% is over and must not warn.
        let e = effective(&rec(0.99, 0.5, 900, 9_000, "rejected"), 1_000);
        assert_eq!(e.five_hour, None);
        assert_eq!(e.seven_day.unwrap().resets_in, Some(8_000));
        assert!(!e.rejected);
        assert_eq!(e.severity(), Severity::Ok);
        let e = effective(&rec(0.99, 0.5, 2_000, 9_000, "rejected"), 1_000);
        assert!(e.rejected);
        // Without a known reset time the number is shown as reported.
        let mut r = rec(0.85, 0.5, 0, 0, "allowed");
        r.five_hour_resets_at = None;
        assert_eq!(effective(&r, 1_000).severity(), Severity::Warn);
    }

    #[test]
    fn labels_show_time_until_reset() {
        let e = effective(
            &rec(0.15, 0.84, 1_000 + 7_800, 1_000 + 104_400, "allowed"),
            1_000,
        );
        assert_eq!(e.label(), "5h 15% (2h 10m) · 7d 84% (1d 5h)");
        assert_eq!(e.short_label(), "5h 15% · 7d 84%");
        let mut r = rec(0.0, 0.47, 0, 0, "allowed");
        r.five_hour_resets_at = None;
        r.seven_day_resets_at = None;
        assert_eq!(effective(&r, 1_000).label(), "5h 0% · 7d 47%");
    }

    #[test]
    fn an_unreadable_reset_time_keeps_the_known_one() {
        assert_eq!(keep_reset(Some(2_000), Some(1_500), 1_000), Some(2_000));
        assert_eq!(keep_reset(None, Some(1_500), 1_000), Some(1_500));
        assert_eq!(keep_reset(None, Some(900), 1_000), None);
        assert_eq!(keep_reset(None, None, 1_000), None);
    }

    #[core::prelude::v1::test]
    fn notices_resets_since_last_asked() {
        let r = rec(0.5, 0.5, 2_000, 9_000, "allowed");
        assert!(!reset_since(&r, 1_000, 1_500));
        assert!(reset_since(&r, 1_000, 2_000));
        assert!(!reset_since(&r, 2_100, 2_500));
    }

    #[test]
    fn details_describe_both_windows() {
        let e = effective(
            &rec(0.15, 0.92, 1_000 + 7_800, 1_000 + 104_400, "allowed"),
            1_000,
        );
        assert_eq!(
            e.details(),
            "5-hour limit: 15% used, resets in 2h 10m\n7-day limit: 92% used, resets in 1d 5h"
        );
        // The 5-hour window already reset; the 7-day one is full and refusing.
        let e = effective(&rec(0.99, 0.97, 900, 9_000, "rejected"), 1_000);
        assert_eq!(
            e.details(),
            "5-hour limit: no current figure\n7-day limit: 97% used, resets in 2h 13m\n\
             Limit reached: new requests are refused until it resets."
        );
        assert_eq!(level(0.5), Severity::Ok);
        assert_eq!(level(0.8), Severity::Warn);
        assert_eq!(level(0.95), Severity::Critical);
    }

    #[test]
    fn durations() {
        assert_eq!(fmt_duration(30), "1m");
        assert_eq!(fmt_duration(3_725), "1h 02m");
        assert_eq!(fmt_duration(200_000), "2d 7h");
    }

    #[core::prelude::v1::test]
    fn says_when_figures_were_read() {
        assert_eq!(updated_label(1_000, 1_030), "Updated just now");
        assert_eq!(updated_label(1_000, 1_300), "Updated 5m ago");
        // A clock set back never shows a negative time.
        assert_eq!(updated_label(1_000, 900), "Updated just now");
    }

    #[test]
    fn worst_window_picked() {
        let e = effective(&rec(0.2, 0.9, 2_000, 9_000, "allowed"), 1_000);
        assert_eq!(e.worst().unwrap().0, "7-day");
    }
}
