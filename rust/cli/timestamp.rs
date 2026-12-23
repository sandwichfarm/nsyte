use std::sync::LazyLock;

use chrono::{Month, NaiveDate, NaiveTime, Weekday};
use regex::Regex;

// 5000-01-01T00:00:00Z, inclusive after conversion to whole UTC seconds.
const MAX_TIMESTAMP: u64 = 95_617_584_000;

// Match the ISO forms accepted by parseTimestamp in src/lib/timestamp.ts.
// The CLI supplies midnight on date-only input and treats a missing zone as UTC.
static ISO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x)
        \A (?<year>[0-9]{4}|\+[0-9]{6})
        (?: -(?<month>[0-9]{2}) (?: -(?<day>[0-9]{2}) )? )?
        (?: T(?<hour>[0-9]{2}):(?<minute>[0-9]{2})
            (?: :(?<second>[0-9]{2}) (?: \.(?<fraction>[0-9]+) )? )?
            (?: Z | (?<sign>[-+])(?<zone_hour>[0-9]{2}):(?<zone_minute>[0-9]{2}) )?
        )? \z",
    )
    .expect("valid ISO timestamp pattern")
});

fn iso_seconds(text: &str) -> Option<i64> {
    let parts = ISO.captures(text)?;
    let number = |name: &str, default| {
        parts.name(name).map_or(default, |m| {
            m.as_str().parse::<i64>().expect("bounded decimal field")
        })
    };
    let year = number("year", 0) as i32;
    let month = number("month", 1) as u32;
    let day = number("day", 1);
    let hour = number("hour", 0);
    let minute = number("minute", 0);
    let second = number("second", 0);
    let zone_hour = number("zone_hour", 0);
    let zone_minute = number("zone_minute", 0);

    if !(1..=31).contains(&day)
        || hour > 24
        || minute > 59
        || second > 59
        || zone_hour > 23
        || zone_minute > 59
    {
        return None;
    }
    // JavaScript accepts 24:00 only at exact midnight, even for sub-millisecond input.
    if hour == 24
        && (minute != 0
            || second != 0
            || parts
                .name("fraction")
                .is_some_and(|m| m.as_str().contains(|c| c != '0')))
    {
        return None;
    }
    let mut offset = zone_hour * 3600 + zone_minute * 60;
    if parts.name("sign").is_some_and(|m| m.as_str() == "-") {
        offset = -offset;
    }

    // JavaScript rolls days through 31 into the next month, e.g. February 30.
    // Adding whole seconds to the first of the month also handles 24:00 and
    // floors fractions correctly on either side of the Unix epoch.
    let start = NaiveDate::from_ymd_opt(year, month, 1)?
        .and_time(NaiveTime::MIN)
        .and_utc()
        .timestamp();
    Some(start + (day - 1) * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

// Limit the legacy Date fallback to English calendar dates in mail headers,
// asctime output and JavaScript Date strings. Numeric inputs stay on the ISO path.
static LEGACY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x-u)
        \A \s* (?:(?<weekday>[A-Za-z]{3,9})(?:,\s*|\s+))?
        (?: (?<day>\d{1,2})(?:\s+|-)(?<month>[A-Za-z]{3,9})(?:\s+|-)
          | (?<first_month>[A-Za-z]{3,9})\s+(?<next_day>\d{1,2}),?\s+ )
        (?: (?<year>\d{2}|\d{4})(?:\s+(?<clock>\d{1,2}:\d\d(?::\d\d(?:\.\d+)?)?))?
          | (?<asctime>\d{1,2}:\d\d:\d\d)\s+(?<last_year>\d{4}) )
        (?: \s* (?: Z | (?<zone>GMT|UTC)?(?<offset>[-+]\d\d(?::?\d\d)?) ) )?
        (?: \s+\([A-Za-z0-9\x20:.,+-]+\) )? \s* \z",
    )
    .expect("valid legacy date pattern")
});

fn legacy_seconds(text: &str) -> Option<i64> {
    // parseTimestamp checks for a literal uppercase T anywhere, including in
    // "Tue" and "Thu". Otherwise it appends a time that invalidates these dates.
    if !text.contains('T') {
        return None;
    }
    let parts = LEGACY.captures(text)?;
    if let Some(weekday) = parts.name("weekday") {
        // V8 ignores a weekday that disagrees with the calendar date.
        weekday.as_str().parse::<Weekday>().ok()?;
    }
    let (month, day) = match parts.name("day") {
        Some(day) => (&parts["month"], day.as_str()),
        None => (&parts["first_month"], &parts["next_day"]),
    };
    let month = month.parse::<Month>().ok()?.number_from_month();
    let (year, clock) = match parts.name("year") {
        Some(year) => (year.as_str(), parts.name("clock")),
        None => (&parts["last_year"], parts.name("asctime")),
    };
    let year = match year.parse::<u16>().expect("two or four decimal digits") {
        y @ 0..=49 => 2000 + y,
        y @ 50..=99 => 1900 + y,
        y => y,
    };
    let (hour, rest) = clock
        .map_or("00:00", |m| m.as_str())
        .split_once(':')
        .expect("clock has minutes");
    let mut iso = format!("{year:04}-{month:02}-{day:0>2}T{hour:0>2}:{rest}");
    if let Some(offset) = parts.name("offset") {
        if clock.is_none() && parts.name("zone").is_none() {
            return None;
        }
        // Only a final ±HH or ±HH:MM prevents the CLI from appending Z.
        // On legacy dates the appended Z overrides compact ±HHMM offsets.
        if offset.end() == text.len() && offset.len() != 5 {
            iso.push_str(offset.as_str());
            if offset.len() == 3 {
                iso.push_str(":00");
            }
        }
    }
    iso_seconds(&iso)
}

/// Parse Unix epoch seconds or an ISO date/time for the global --created-at option.
pub(super) fn parse(text: &str) -> Option<u64> {
    let seconds = if text.bytes().all(|c| c.is_ascii_digit()) {
        text.parse().ok()?
    } else {
        u64::try_from(iso_seconds(text).or_else(|| legacy_seconds(text))?).ok()?
    };
    (seconds <= MAX_TIMESTAMP).then_some(seconds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digit_strings_always_mean_epoch_seconds() {
        for (input, expected) in [
            ("0", 0),
            ("00001234", 1234),
            ("2026", 2026),
            ("20260102", 20260102),
            ("1700000000", 1_700_000_000),
            ("95617584000", MAX_TIMESTAMP),
        ] {
            assert_eq!(parse(input), Some(expected), "{input}");
        }
        for input in [
            "",
            "garbage",
            "-0",
            "-1",
            "+1",
            "1.5",
            "1e3",
            " 123",
            "123 ",
            "۱۲۳",
            "95617584001",
            "99999999999999999999999",
        ] {
            assert_eq!(parse(input), None, "{input}");
        }
    }

    #[test]
    fn optional_seconds_fractions_and_offsets_resolve_to_utc() {
        for input in [
            "1705320000",
            "2024-01-15T12:00:00Z",
            "2024-01-15T12:00:00.999Z",
            "2024-01-15T12:00:00.999999999999999",
            "2024-01-15T13:00:00+01:00",
            "2024-01-15T13:00+01:00",
            "2024-01-15T06:30-05:30",
            "2024-01-15T12:00:00",
            "2024-01-15T12:00",
            "2024-01-15T12:00Z",
        ] {
            assert_eq!(parse(input), Some(1_705_320_000), "{input}");
        }
        assert_eq!(parse("2026-01-02T03:04+01:00"), Some(1_767_319_440));
        assert_eq!(parse("2026-01-02T03:04:05.67+01:00"), Some(1_767_319_445));
    }

    #[test]
    fn omitted_calendar_fields_use_the_first_month_and_day() {
        for input in [
            "2026-01",
            "2026-01-01",
            "2026T00:00Z",
            "+002026",
            "+002026-01",
        ] {
            assert_eq!(parse(input), Some(1_767_225_600), "{input}");
        }
        assert_eq!(parse("2024-01-15"), Some(1_705_276_800));
        assert_eq!(parse("2026-01T03:04:00"), Some(1_767_236_640));
        assert_eq!(parse("+002026-01-02"), Some(1_767_312_000));
    }

    #[test]
    fn calendar_overflow_and_exact_midnight_match_javascript_dates() {
        for (input, expected) in [
            ("2026-02-29", 1_772_323_200),
            ("2026-02-30", 1_772_409_600),
            ("2026-02-31", 1_772_496_000),
            ("2026-04-31", 1_777_593_600),
            ("2000-02-29", 951_782_400),
            ("2100-02-29", 4_107_542_400),
            ("2026-01-02T24:00", 1_767_398_400),
            ("2026-01-02T24:00:00.000000Z", 1_767_398_400),
            ("2024-02-29T24:00:00Z", 1_709_251_200),
            ("2026-02-29T24:00+01:30", 1_772_404_200),
        ] {
            assert_eq!(parse(input), Some(expected), "{input}");
        }
    }

    #[test]
    fn bounds_apply_after_rollover_offset_and_fractional_flooring() {
        for input in [
            "1970-01-01",
            "1969-12-31T24:00Z",
            "1969-12-31T00:01-23:59",
            "1970-01-01T01:00:00.999+01:00",
            "+001970T00:00",
        ] {
            assert_eq!(parse(input), Some(0), "{input}");
        }
        for input in [
            "5000-01-01",
            "4999-12-31T24:00:00Z",
            "5000-01-01T00:00:00.999Z",
            "5000-01-01T23:59+23:59",
        ] {
            assert_eq!(parse(input), Some(MAX_TIMESTAMP), "{input}");
        }
        for input in [
            "1969-12-31",
            "1969-12-31T23:59:59.999Z",
            "1970-01-01T00:00+00:01",
            "5000-01-01T23:59:01+23:59",
            "5000-01-01T00:00-00:01",
            "6000-01-01T00:00:00Z",
            "+999999-01-01",
        ] {
            assert_eq!(parse(input), None, "{input}");
        }
    }

    #[test]
    fn legacy_english_dates_require_the_cli_uppercase_t_trigger() {
        for input in [
            "Tue, 20 Jan 2026 03:04:05Z",
            "Tue, 20 Jan 2026 03:04:05",
            "Thu, 20 Jan 2026 03:04:05 Z",
            "Tuesday, 20-Jan-26 03:04:05Z",
            "Tuesday, January 20, 2026 3:04:05",
            "Tue Jan 20 03:04:05 2026",
            "Tue Jan 20 2026 03:04:05.123Z",
            "SAT, 20 JAN 2026 03:04:05Z",
        ] {
            assert_eq!(parse(input), Some(1_768_878_245), "{input}");
        }
        assert_eq!(parse("Thu, 01 Jan 1970 00:00:00Z"), Some(0));
        assert_eq!(parse("Thu Jan  1 00:00:00 1970"), Some(0));
        assert_eq!(parse("Thu, 1 Jan 70"), Some(0));
        assert_eq!(parse("Tue, 20 Jan 2026"), Some(1_768_867_200));
        assert_eq!(parse("Sat, 30 OCT 2021 12:00:00Z"), Some(1_635_595_200));
        assert_eq!(parse("30 OCT 2021 12:00:00Z"), Some(1_635_595_200));
        assert_eq!(parse("Tue, 30 Feb 2024 24:00:00Z"), Some(1_709_337_600));
        assert_eq!(parse("Tue, 1 Jan 5000 00:00:00"), Some(MAX_TIMESTAMP));
    }

    #[test]
    fn legacy_zone_suffixes_match_the_cli_utc_default() {
        for (input, expected) in [
            ("Tue, 20 Jan 2026 03:04:05 +01:00", 1_768_874_645),
            ("Tue, 20 Jan 2026 03:04:05-01:30", 1_768_883_645),
            ("Tue, 20 Jan 2026 03:04:05 +03", 1_768_867_445),
            ("Tue, 20 Jan 2026 03:04:05 -0700", 1_768_878_245),
            ("Tue, 20 Jan 2026 GMT+01:00", 1_768_863_600),
            ("Fri Jan 02 2026 03:04:05 GMT+01:00", 1_767_319_445),
            (
                "Fri Jan 02 2026 03:04:05 GMT+0200 (South Africa Standard Time)",
                1_767_323_045,
            ),
            ("Tue, 20 Jan 2026 03:04:05 +01:00 (UTC)", 1_768_878_245),
        ] {
            assert_eq!(parse(input), Some(expected), "{input}");
        }
    }

    #[test]
    fn legacy_fallback_keeps_invalid_dates_and_named_zones_out() {
        for input in [
            "Fri, 02 Jan 2026 03:04:05Z",
            "tue, 20 Jan 2026 03:04:05Z",
            "Tue, 20 Jan 2026 03:04:05 GMT",
            "Thu, 01 Jan 1970 00:00:00 UTC",
            "Tue, 20 Jan 2026 03:04:05z",
            "Tue, 20 Jan 2026 +01:00",
            "Tue, 20 Jan 2026 25:00:00Z",
            "Tue, 32 Jan 2026 03:04:05Z",
            "Tue, 20 Bad 2026 03:04:05Z",
            "Tue, 20 Jan 2026 03:04:05 extra",
            "Today, 20 Jan 2026 03:04:05Z",
            "Thu, 01 Jan 1970 00:00:00 +03:00",
            "Tue, 1 Jan 5000 00:00:01Z",
            "Tue, 1 Jan 69 00:00Z",
        ] {
            assert_eq!(parse(input), None, "{input}");
        }
    }

    #[test]
    fn reject_invalid_iso_syntax_and_out_of_range_fields() {
        for input in [
            "2026-1-2",
            "2026-01-2",
            "2026-1",
            "2026-00-01",
            "2026-13-01",
            "2026-01-00",
            "2026-01-32",
            "2026-01-02Z",
            "2026-01-02 03:04:05",
            "2026-01-02t03:04:05Z",
            "2026-01-02T03:04:05z",
            "2026-01-02T03:04Z\n",
            "2026-01-02T1:00Z",
            "2026-01-02T01:1Z",
            "2026-01-02T01:01:1Z",
            "2026-01-02T01:00.5Z",
            "2026-01-02T01:00:00.Z",
            "2026-01-02T01:00:00,1Z",
            "2026-01-02T03:04+01",
            "2026-01-02T03:04+0100",
            "2026-01-02T03:04+24:00",
            "2026-01-02T03:04-01:60",
            "2026-01-02T03:60",
            "2026-01-02T23:59:60Z",
            "2026-01-02T24:00:00.0001Z",
            "2026-01-02T24:00:01Z",
            "2026-01-02T24:01",
            "2026-01-02T25:00",
            "+2026-01-02",
            "002026-01-02",
        ] {
            assert_eq!(parse(input), None, "{input}");
        }
    }
}
