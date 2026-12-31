//! Instants and local days: milliseconds since the Unix epoch inside the core (the bridge speaks `*_ms`),
//! `google.protobuf.Timestamp` on the wire, `jiff` for wall-clock maths in the device zone.
use std::sync::{Arc, PoisonError, RwLock};

use jiff::{
    Timestamp,
    civil::{Date, date},
    tz::TimeZone,
};

use crate::pb;

pub const SECOND_MS: i64 = 1_000;
pub const MINUTE_MS: i64 = 60 * SECOND_MS;
pub const HOUR_MS: i64 = 60 * MINUTE_MS;
pub const DAY_MS: i64 = 24 * HOUR_MS;

/// Wall-clock now in milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn to_proto(ms: i64) -> prost_types::Timestamp {
    prost_types::Timestamp {
        seconds: ms.div_euclid(1000),
        nanos: (ms.rem_euclid(1000) * 1_000_000) as i32,
    }
}

pub fn from_proto(ts: &prost_types::Timestamp) -> i64 {
    ts.seconds
        .saturating_mul(1000)
        .saturating_add(i64::from(ts.nanos) / 1_000_000)
}

/// An optional proto timestamp in milliseconds (unset → None).
pub fn opt_ms(ts: &Option<prost_types::Timestamp>) -> Option<i64> {
    ts.as_ref().map(from_proto)
}

/// The zone of an IANA name; the system zone when the name is empty or unknown, UTC as the last resort.
pub fn zone(name: &str) -> TimeZone {
    if !name.is_empty()
        && let Ok(tz) = TimeZone::get(name)
    {
        return tz;
    }
    TimeZone::try_system().unwrap_or(TimeZone::UTC)
}

/// The IANA name of the system zone ("UTC" when the system does not say).
pub fn system_zone_name() -> String {
    TimeZone::try_system()
        .ok()
        .and_then(|tz| tz.iana_name().map(str::to_string))
        .unwrap_or_else(|| "UTC".to_string())
}

/// The device zone, shared by the parts of one [`crate::Core`] (session, photo loop, reminders). A suspended app
/// lives for days and its person travels: [`crate::Core::refresh_zone`] re-reads `app.info.timezone` on every
/// foreground and before reminders are planned, and every part sees the new zone at once.
#[derive(Clone)]
pub struct DeviceZone {
    inner: Arc<RwLock<(String, TimeZone)>>,
}

impl DeviceZone {
    /// `name` as `app.info` reports it; empty or unknown names use the system zone (see [`zone`]).
    pub fn new(name: &str) -> Self {
        Self {
            inner: Arc::new(RwLock::new((name.to_string(), zone(name)))),
        }
    }

    /// The IANA name the platform reported ("" = it did not say).
    pub fn name(&self) -> String {
        self.inner
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .0
            .clone()
    }

    pub fn get(&self) -> TimeZone {
        self.inner
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .1
            .clone()
    }

    /// Moves to `name`; true when it changed. An empty name changes nothing.
    pub fn set(&self, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        let mut g = self.inner.write().unwrap_or_else(PoisonError::into_inner);
        if g.0 == name {
            return false;
        }
        *g = (name.to_string(), zone(name));
        true
    }
}

impl std::fmt::Debug for DeviceZone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("DeviceZone").field(&self.name()).finish()
    }
}

pub fn timestamp(ms: i64) -> Timestamp {
    Timestamp::from_millisecond(ms).unwrap_or(Timestamp::UNIX_EPOCH)
}

/// The local calendar day of an instant.
pub fn local_date(ms: i64, tz: &TimeZone) -> Date {
    timestamp(ms).to_zoned_datetime(tz.clone()).date()
}

/// The instant of the start of a local day (DST-safe: the first instant of that date in `tz`).
pub fn day_start_ms(d: Date, tz: &TimeZone) -> i64 {
    d.to_zoned_datetime(tz.clone())
        .map(|z| z.timestamp().as_millisecond())
        .unwrap_or(0)
}

/// Local midnight of the day of `ms`.
pub fn local_midnight_ms(ms: i64, tz: &TimeZone) -> i64 {
    day_start_ms(local_date(ms, tz), tz)
}

pub fn date_from_proto(d: &pb::LocalDate) -> Option<Date> {
    let (y, m, dd) = (
        i16::try_from(d.year).ok()?,
        i8::try_from(d.month).ok()?,
        i8::try_from(d.day).ok()?,
    );
    Date::new(y, m, dd).ok()
}

pub fn date_to_proto(d: Date) -> pb::LocalDate {
    pb::LocalDate {
        year: i32::from(d.year()),
        month: i32::from(d.month()),
        day: i32::from(d.day()),
    }
}

/// "2026-12-26" → a date (the bridge's `health.read_daily` format).
pub fn parse_ymd(s: &str) -> Option<Date> {
    let mut it = s.trim().splitn(3, '-');
    let y: i16 = it.next()?.parse().ok()?;
    let m: i8 = it.next()?.parse().ok()?;
    let d: i8 = it.next()?.parse().ok()?;
    Date::new(y, m, d).ok()
}

/// "20261226": compact dates for stable notification ids.
pub fn ymd_compact(d: Date) -> String {
    format!("{:04}{:02}{:02}", d.year(), d.month(), d.day())
}

/// Days since 1970-01-01 (negative before): rotates copy variants by date.
pub fn day_ordinal(d: Date) -> i64 {
    (d - date(1970, 1, 1)).get_days() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proto_round_trip() {
        for ms in [0, 1, 999, 1_735_000_000_123, -1, -1001] {
            assert_eq!(from_proto(&to_proto(ms)), ms, "{ms}");
        }
        assert_eq!(
            to_proto(-1),
            prost_types::Timestamp {
                seconds: -1,
                nanos: 999_000_000
            }
        );
    }

    #[test]
    fn local_days() {
        let tz = zone("Europe/Berlin");
        // 2026-12-25T23:30:00Z is 00:30 on the 26th in Berlin.
        let ms = 1_798_241_400_000;
        assert_eq!(local_date(ms, &tz), date(2026, 12, 26));
        assert_eq!(local_midnight_ms(ms, &tz), 1_798_239_600_000); // 2026-12-25T23:00:00Z
        assert_eq!(parse_ymd("2026-12-26"), Some(date(2026, 12, 26)));
        assert_eq!(parse_ymd("2026-02-30"), None);
        assert_eq!(ymd_compact(date(2026, 1, 5)), "20260105");
        assert_eq!(day_ordinal(date(1970, 1, 2)), 1);
        let p = date_to_proto(date(2026, 12, 26));
        assert_eq!(date_from_proto(&p), Some(date(2026, 12, 26)));
        assert_eq!(
            date_from_proto(&pb::LocalDate {
                year: 2026,
                month: 13,
                day: 1
            }),
            None
        );
    }

    #[test]
    fn unknown_zone_falls_back() {
        // Unknown names never panic; the fallback is the system zone or UTC.
        let _ = zone("Mars/Olympus_Mons");
        assert_eq!(zone("UTC").iana_name(), Some("UTC"));
    }

    #[test]
    fn device_zone_is_shared_and_moves() {
        let z = DeviceZone::new("Europe/Berlin");
        let other = z.clone();
        assert_eq!(z.name(), "Europe/Berlin");
        assert!(!z.set("Europe/Berlin"), "same zone: no change");
        assert!(!z.set("  "), "an empty name changes nothing");
        assert!(z.set("Asia/Tokyo"));
        // Every clone sees the move.
        assert_eq!(other.name(), "Asia/Tokyo");
        assert_eq!(other.get().iana_name(), Some("Asia/Tokyo"));
        // 2026-12-25T23:30:00Z is already the 26th in Tokyo and in Berlin, 08:30 vs 00:30.
        assert_eq!(
            local_date(1_798_241_400_000, &other.get()),
            date(2026, 12, 26)
        );
    }
}
