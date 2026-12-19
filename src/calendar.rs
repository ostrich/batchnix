//! Local civil time for CMD output and file date comparisons.
//! Durations and transfer timestamps stay in their native representation.

use std::io;
use std::time::{Duration, SystemTime};

pub(crate) use jiff::civil::{Date, DateTime, Time};
use jiff::{Timestamp, ToSpan, tz::TimeZone};

pub(crate) fn now() -> DateTime {
    crate::platform::time_zone::system().to_datetime(Timestamp::now())
}

pub(crate) fn days_from_today(days: i64) -> Option<Date> {
    now().date().checked_add(days.days()).ok()
}

pub(crate) fn cmd_date(now: DateTime) -> String {
    now.strftime("%a %m/%d/%Y").to_string()
}

pub(crate) fn cmd_time(now: DateTime) -> String {
    format!(
        "{:2}:{:02}:{:02}.{:02}",
        now.hour(),
        now.minute(),
        now.second(),
        now.subsec_nanosecond() / 10_000_000
    )
}

// XCOPY accepts dates up to 30827, well beyond Jiff's year 9999.
// Keep the real year in comparisons, including for distant FILETIME values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct FileDate {
    year: i32,
    month: i8,
    day: i8,
}

impl From<Date> for FileDate {
    fn from(date: Date) -> Self {
        Self {
            year: date.year().into(),
            month: date.month(),
            day: date.day(),
        }
    }
}

impl FileDate {
    pub(crate) fn new(year: i32, month: i8, day: i8) -> Option<Self> {
        // The Gregorian leap-year rules repeat every 400 years.
        Date::new(year.rem_euclid(400) as i16, month, day).ok()?;
        Some(Self { year, month, day })
    }

    pub(crate) fn short(self) -> String {
        format!("{}/{}/{:04}", self.month, self.day, self.year)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct FileTime {
    pub(crate) date: FileDate,
    pub(crate) time: Time,
}

impl From<DateTime> for FileTime {
    fn from(dt: DateTime) -> Self {
        Self {
            date: dt.date().into(),
            time: dt.time(),
        }
    }
}

impl FileTime {
    pub(crate) fn listing(self, separator: &str) -> String {
        let FileDate { year, month, day } = self.date;
        format!(
            "{month:02}/{day:02}/{year:04}{separator}{}",
            self.time.strftime("%I:%M %p")
        )
    }

    pub(crate) fn clock(self) -> String {
        self.time.strftime("%-I:%M:%S %p").to_string()
    }

    pub(crate) fn timestamp(self) -> String {
        let FileDate { year, month, day } = self.date;
        format!(
            "{year:04}/{month:02}/{day:02} {}",
            self.time.strftime("%H:%M:%S")
        )
    }
}

pub(crate) fn local(time: SystemTime) -> io::Result<FileTime> {
    in_zone(time, &crate::platform::time_zone::system())
}

fn in_zone(time: SystemTime, zone: &TimeZone) -> io::Result<FileTime> {
    if let Ok(stamp) = Timestamp::try_from(time) {
        return Ok(zone.to_datetime(stamp).into());
    }

    // Far-future time zones use recurring transition rules. Move the
    // instant back by whole Gregorian cycles, then restore the local year.
    const CYCLE: u64 = 146_097 * 86_400;
    let elapsed = time
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(io::Error::other)?;
    // Anchor at 2400-01-01 UTC, one cycle after the start of 2000.
    const ANCHOR: u64 = 946_684_800 + CYCLE;
    let invalid = || io::Error::other("File timestamp outside supported calendar range");
    let cycles = elapsed.as_secs().checked_sub(ANCHOR).ok_or_else(invalid)? / CYCLE;
    let shifted = elapsed - Duration::from_secs(cycles * CYCLE);
    let stamp = Timestamp::new(shifted.as_secs() as i64, shifted.subsec_nanos() as i32)
        .map_err(|_| invalid())?;
    let mut result = FileTime::from(zone.to_datetime(stamp));
    let years = i32::try_from(cycles * 400).map_err(io::Error::other)?;
    result.date.year = result.date.year.checked_add(years).ok_or_else(invalid)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    #[test]
    fn cmd_and_file_formats_keep_their_own_padding() {
        let midnight = date(2024, 2, 29).at(0, 5, 9, 129_999_999);
        assert_eq!(cmd_date(midnight), "Thu 02/29/2024");
        assert_eq!(cmd_time(midnight), " 0:05:09.12");
        let stamp = FileTime::from(midnight);
        assert_eq!(stamp.listing("  "), "02/29/2024  12:05 AM");
        assert_eq!(stamp.listing(" "), "02/29/2024 12:05 AM");
        assert_eq!(stamp.date.short(), "2/29/2024");
        assert_eq!(stamp.timestamp(), "2024/02/29 00:05:09");
        assert_eq!(stamp.clock(), "12:05:09 AM");
        let afternoon = date(2024, 2, 29).at(13, 2, 3, 0);
        assert_eq!(FileTime::from(afternoon).clock(), "1:02:03 PM");
        assert_eq!(
            FileTime::from(afternoon).listing(" "),
            "02/29/2024 01:02 PM"
        );
    }

    #[test]
    fn local_dates_follow_midnight_and_both_dst_transitions() {
        // Use explicit rules so the test is independent of the machine's TZ.
        let zone = TimeZone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap();
        for (utc, expected) in [
            ("2024-03-10T04:59:59Z", "2024/03/09 23:59:59"),
            ("2024-03-10T05:00:00Z", "2024/03/10 00:00:00"),
            ("2024-03-10T06:59:59Z", "2024/03/10 01:59:59"),
            ("2024-03-10T07:00:00Z", "2024/03/10 03:00:00"),
            ("2024-11-03T05:59:59Z", "2024/11/03 01:59:59"),
            ("2024-11-03T06:00:00Z", "2024/11/03 01:00:00"),
        ] {
            let time = SystemTime::try_from(utc.parse::<Timestamp>().unwrap()).unwrap();
            assert_eq!(in_zone(time, &zone).unwrap().timestamp(), expected);
        }
    }

    #[test]
    fn extended_file_dates_compare_by_real_local_year() {
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(253_402_300_800);
        let stamp = in_zone(start, &TimeZone::UTC).unwrap();
        assert_eq!(stamp.timestamp(), "10000/01/01 00:00:00");
        assert!(stamp.date > Date::MAX.into());
        assert!(stamp.date < FileDate::new(30827, 1, 1).unwrap());
        let west = TimeZone::posix("EST5").unwrap();
        assert_eq!(
            in_zone(start, &west).unwrap().timestamp(),
            "9999/12/31 19:00:00"
        );
        assert!(FileDate::new(10000, 2, 29).is_some());
        assert!(FileDate::new(10100, 2, 29).is_none());
    }
}
