//! Bounded presentation only; never changes stored spreadsheet evidence.
use crate::model::{CellStyle, DateSystem, DetectedFormat, NumberFormatOrigin, Workbook};

pub(crate) const EXCEL_1900_SERIAL_60: &str = "[Excel 1900 serial 60: fictitious leap day]";

#[derive(Clone, Copy)]
struct DisplayFormat<'a> {
    id: Option<u32>,
    code: Option<&'a str>,
    origin: NumberFormatOrigin,
    applied: bool,
}

pub(crate) fn cell_calendar_date(
    value: f64,
    style: &CellStyle,
    workbook: &Workbook,
) -> Option<String> {
    let format = display_format(style, workbook)?;
    normalized_date(value, format, workbook.date_system)
}

pub(crate) fn cell_date_or_time(
    value: f64,
    style: &CellStyle,
    workbook: &Workbook,
) -> Option<String> {
    let format = display_format(style, workbook)?;
    normalized_clean_value(value, format, workbook.date_system)
}

pub(crate) fn number_format_applied(style: &CellStyle, workbook: &Workbook) -> bool {
    display_format(style, workbook).is_some_and(|format| {
        // OOXML defines these two percent formats even when only an ID
        // was recorded. Older BIFF format numbers may be workbook-specific.
        let standard_percent = workbook.format == DetectedFormat::OoxmlSpreadsheet
            && matches!(format.id, Some(9 | 10))
            && format.code.is_none();
        format.applied && (format.origin != NumberFormatOrigin::Unresolved || standard_percent)
    })
}

fn display_format<'a>(style: &'a CellStyle, workbook: &Workbook) -> Option<DisplayFormat<'a>> {
    if let Some(effective) = &style.effective_number_format {
        return Some(DisplayFormat {
            id: Some(effective.number_format_id),
            code: effective.number_format_code.as_deref(),
            origin: effective.number_format_origin,
            applied: true,
        });
    }
    let resolved = match style.xf_id {
        None => true,
        Some(index) => workbook
            .styles
            .cell_style_formats
            .get(index as usize)
            .is_some_and(|base| {
                base.number_format_id.unwrap_or(0) == style.number_format_id.unwrap_or(0)
                    || base.number_format_id.unwrap_or(0) == 0
                    || style.apply_number_format == Some(true)
            }),
    };
    resolved.then_some(DisplayFormat {
        id: style.number_format_id,
        code: style.number_format_code.as_deref(),
        origin: style.number_format_origin,
        applied: style.apply_number_format != Some(false),
    })
}

fn normalized_clean_value(
    value: f64,
    format: DisplayFormat<'_>,
    system: DateSystem,
) -> Option<String> {
    normalized_date(value, format, system).or_else(|| normalized_time(value, format))
}

const MILLIS_PER_HOUR: u64 = 3_600_000;
const MILLIS_PER_MINUTE: u64 = 60_000;
const MILLIS_PER_SECOND: u64 = 1_000;
const MILLIS_PER_DAY: u64 = 86_400_000;

enum TimePattern {
    Hours {
        elapsed: bool,
        seconds_in_format: bool,
        meridiem_separator: Option<&'static str>,
        fraction: Option<u32>,
    },
    Minutes {
        elapsed: bool,
        width: usize,
        separator: &'static str,
        fraction: u32,
    },
    ElapsedUnit {
        unit: u64,
        width: usize,
        fraction: u32,
    },
}

fn normalized_time(value: f64, format: DisplayFormat<'_>) -> Option<String> {
    // Bound multiplication before integer conversion, including elapsed hours.
    // Time-only formats do not depend on the workbook's calendar epoch.
    if !format.applied || !value.is_finite() || !(0.0..=2_958_465.0).contains(&value) {
        return None;
    }
    let pattern = match format.origin {
        NumberFormatOrigin::BuiltIn => match format.id? {
            id @ (18..=21 | 46) => TimePattern::Hours {
                elapsed: id == 46,
                seconds_in_format: matches!(id, 19 | 21 | 46),
                meridiem_separator: (id < 20).then_some(" "),
                fraction: None,
            },
            id @ (45 | 47) => TimePattern::Minutes {
                elapsed: false,
                width: 2,
                separator: ":",
                fraction: u32::from(id == 47),
            },
            _ => return None,
        },
        NumberFormatOrigin::Custom => custom_time(format.code?)?,
        NumberFormatOrigin::Unresolved => return None,
    };

    Some(match pattern {
        TimePattern::Hours {
            elapsed,
            seconds_in_format,
            meridiem_separator,
            fraction,
        } => {
            let days = if elapsed { value } else { value.fract() };
            let millis = time_millis(days, fraction.unwrap_or(3));
            let millis = if elapsed {
                millis
            } else {
                millis % MILLIS_PER_DAY
            };
            render_hours(millis, seconds_in_format, meridiem_separator, fraction)
        }
        TimePattern::Minutes {
            elapsed,
            width,
            separator,
            fraction,
        } => {
            let millis = time_millis(if elapsed { value } else { value.fract() }, fraction);
            let minutes = millis / MILLIS_PER_MINUTE;
            let minutes = if elapsed { minutes } else { minutes % 60 };
            let seconds = millis / MILLIS_PER_SECOND % 60;
            let mut text = format!("{minutes:0width$}{separator}{seconds:02}");
            append_time_fraction(&mut text, millis, fraction);
            text
        }
        TimePattern::ElapsedUnit {
            unit,
            width,
            fraction,
        } => {
            let display_precision = if unit == MILLIS_PER_SECOND {
                fraction
            } else {
                3
            };
            let millis = time_millis(value, display_precision);
            let count = millis / unit;
            let mut text = format!("{count:0width$}");
            append_time_fraction(&mut text, millis, fraction);
            text
        }
    })
}

fn time_millis(days: f64, fraction: u32) -> u64 {
    let millis = (days * MILLIS_PER_DAY as f64).round() as u64;
    let step = 10_u64.pow(3 - fraction);
    (millis + step / 2) / step * step
}

fn append_time_fraction(text: &mut String, millis: u64, digits: u32) {
    if digits > 0 {
        let fraction = millis % MILLIS_PER_SECOND / 10_u64.pow(3 - digits);
        text.push_str(&format!(".{fraction:0width$}", width = digits as usize));
    }
}

fn render_hours(
    millis: u64,
    seconds_in_format: bool,
    meridiem_separator: Option<&'static str>,
    fraction: Option<u32>,
) -> String {
    let hours = millis / MILLIS_PER_HOUR;
    let minutes = millis / MILLIS_PER_MINUTE % 60;
    let second = millis / MILLIS_PER_SECOND % 60;
    let subsecond = millis % MILLIS_PER_SECOND;
    let display_hours = if meridiem_separator.is_some() {
        (hours + 11) % 12 + 1
    } else {
        hours
    };
    let mut result = format!("{display_hours:02}:{minutes:02}");
    if seconds_in_format || second != 0 || subsecond != 0 {
        result.push_str(&format!(":{second:02}"));
    }
    if let Some(digits) = fraction {
        append_time_fraction(&mut result, millis, digits);
    } else if subsecond != 0 {
        result.push_str(format!(".{subsecond:03}").trim_end_matches('0'));
    }
    if let Some(separator) = meridiem_separator {
        result.push_str(separator);
        result.push_str(if hours < 12 { "AM" } else { "PM" });
    }
    result
}

fn custom_time(code: &str) -> Option<TimePattern> {
    if code.len() > 64 {
        return None;
    }
    let lower = code.to_ascii_lowercase();
    let code = lower.strip_suffix(";@").unwrap_or(&lower);
    let (code, meridiem_separator) = if let Some(clock) = code.strip_suffix("am/pm") {
        match clock
            .strip_suffix(r"\ ")
            .or_else(|| clock.strip_suffix(r#"" ""#))
            .or_else(|| clock.strip_suffix(' '))
        {
            Some(clock) => (clock, Some(" ")),
            None => (clock, Some("")),
        }
    } else {
        (code, None)
    };
    let (code, fraction) = match code.rsplit_once('.') {
        Some((code, "0")) => (code, Some(1)),
        Some((code, "00")) => (code, Some(2)),
        Some((code, "000")) => (code, Some(3)),
        Some(_) => return None,
        None => (code, None),
    };
    let hours = match code {
        "h:mm" | "hh:mm" => Some((false, false)),
        "h:mm:ss" | "hh:mm:ss" => Some((false, true)),
        "[h]:mm" | "[hh]:mm" => Some((true, false)),
        "[h]:mm:ss" | "[hh]:mm:ss" => Some((true, true)),
        _ => None,
    };
    if let Some((elapsed, seconds_in_format)) = hours {
        return (!(elapsed && meridiem_separator.is_some())
            && (seconds_in_format || fraction.is_none()))
        .then_some(TimePattern::Hours {
            elapsed,
            seconds_in_format,
            meridiem_separator,
            fraction,
        });
    }
    if meridiem_separator.is_some() {
        return None;
    }
    let digits = fraction.unwrap_or(0);
    let (elapsed, width, separator) = match code {
        "mm:ss" => (false, 2, ":"),
        "mmss" if fraction.is_some() => (false, 2, ""),
        "[m]:ss" => (true, 1, ":"),
        "[mm]:ss" => (true, 2, ":"),
        _ => {
            let (unit, width) = match code {
                "[h]" if fraction.is_none() => (MILLIS_PER_HOUR, 1),
                "[hh]" if fraction.is_none() => (MILLIS_PER_HOUR, 2),
                "[m]" if fraction.is_none() => (MILLIS_PER_MINUTE, 1),
                "[mm]" if fraction.is_none() => (MILLIS_PER_MINUTE, 2),
                "[s]" => (MILLIS_PER_SECOND, 1),
                "[ss]" => (MILLIS_PER_SECOND, 2),
                _ => return None,
            };
            return Some(TimePattern::ElapsedUnit {
                unit,
                width,
                fraction: digits,
            });
        }
    };
    Some(TimePattern::Minutes {
        elapsed,
        width,
        separator,
        fraction: digits,
    })
}

fn normalized_date(value: f64, format: DisplayFormat<'_>, system: DateSystem) -> Option<String> {
    if !format.applied || !value.is_finite() || value < 0.0 {
        return None;
    }
    let time = match format.origin {
        NumberFormatOrigin::BuiltIn => match format.id? {
            14..=17 => false,
            22 => true,
            _ => return None,
        },
        NumberFormatOrigin::Custom => custom_date(format.code?)?,
        NumberFormatOrigin::Unresolved => return None,
    };
    // Restrict to the calendar years supported by spreadsheet dates, before casts.
    let (epoch, max) = match system {
        DateSystem::Excel1900 => (693_594_i64, 2_958_465.0),
        DateSystem::Excel1904 => (695_055_i64, 2_957_003.0),
        DateSystem::Gregorian1900 => (693_593_i64, 2_958_465.0),
        DateSystem::Unknown => return None,
    };
    if value.floor() > max {
        return None;
    }
    if system == DateSystem::Excel1900 && value < 1.0 {
        return None;
    }
    let day = value.floor() as i64;
    if system == DateSystem::Excel1900 && day == 60 {
        return Some(EXCEL_1900_SERIAL_60.into());
    }
    // Days since 0001-01-01, with the Excel fictitious leap day removed.
    let mut days = epoch + day - i64::from(system == DateSystem::Excel1900 && day > 60);
    let millis = ((value - value.floor()) * 86_400_000.0).round() as i64;
    let millis = if time && millis == 86_400_000 {
        days += 1;
        0
    } else {
        millis
    };
    let (year, mut remaining) = gregorian_year_day(days);
    if year > 9999 {
        return None;
    }
    let lengths = [
        31,
        if leap(year) { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 1;
    for length in lengths {
        if remaining < length {
            break;
        }
        remaining -= length;
        month += 1;
    }
    let mut result = format!("{year:04}-{month:02}-{:02}", remaining + 1);
    if time {
        result.push_str(&format!(
            "T{:02}:{:02}:{:02}",
            millis / 3_600_000,
            millis / 60_000 % 60,
            millis / 1000 % 60
        ));
        if millis % 1000 != 0 {
            result.push_str(&format!(".{:03}", millis % 1000));
        }
    }
    Some(result)
}

fn leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

// Zero-based days from 0001-01-01 to a year and zero-based day within that year.
// The caller has already bounded the spreadsheet serial to supported years.
fn gregorian_year_day(days: i64) -> (i64, i64) {
    debug_assert!(days >= 0);
    let cycles = days / 146_097;
    let mut remaining = days % 146_097;
    // The final day of a 400-year cycle belongs to its fourth century;
    // likewise, the final leap day of a four-year group stays in year four.
    let centuries = (remaining / 36_524).min(3);
    remaining -= centuries * 36_524;
    let groups = remaining / 1_461;
    remaining %= 1_461;
    let years = (remaining / 365).min(3);
    remaining -= years * 365;
    (
        cycles * 400 + centuries * 100 + groups * 4 + years + 1,
        remaining,
    )
}

// Deliberately not a general Excel formatter. Reject sections, conditions,
// durations, locale directives, arbitrary letters and numeric formatting.
fn custom_date(code: &str) -> Option<bool> {
    if code.len() > 1024 {
        return None;
    }
    let mut chars = code.chars();
    let (mut year, mut month, mut day, mut time) = (false, false, false, false);
    while let Some(ch) = chars.next() {
        match ch.to_ascii_lowercase() {
            '"' => loop {
                match chars.next() {
                    Some('"') => break,
                    Some(_) => (),
                    None => return None,
                }
            },
            '\\' => {
                chars.next()?;
            }
            'y' => year = true,
            'm' => month = true,
            'd' => day = true,
            'h' | 's' => time = true,
            ' ' | '-' | '/' | ':' | '.' | ',' => (),
            _ => return None,
        }
    }
    (month && (year || day)).then_some(time)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycle_conversion_matches_every_day_of_the_supported_gregorian_calendar() {
        // Independent sequential oracle: advance by the calendar's year
        // lengths, without using the inverse cycle arithmetic under test.
        let mut days = 0;
        for year in 1..=9999 {
            let length = if leap(year) { 366 } else { 365 };
            for day in 0..length {
                assert_eq!(gregorian_year_day(days), (year, day), "day {days}");
                days += 1;
            }
        }
        assert_eq!(days, 3_652_059);
    }

    fn date(value: f64, system: DateSystem, code: Option<&str>) -> Option<String> {
        normalized_date(value, test_format(14, code), system)
    }

    fn test_format(id: u32, code: Option<&str>) -> DisplayFormat<'_> {
        DisplayFormat {
            id: Some(id),
            code,
            origin: if code.is_some() {
                NumberFormatOrigin::Custom
            } else {
                NumberFormatOrigin::BuiltIn
            },
            applied: true,
        }
    }

    #[test]
    fn clean_time_works_in_both_calendars_without_changing_date_presentation() {
        let format = test_format(167, Some("h:mm;@"));
        for system in [
            DateSystem::Excel1900,
            DateSystem::Excel1904,
            DateSystem::Unknown,
        ] {
            assert_eq!(
                normalized_clean_value(0.375, format, system).as_deref(),
                Some("09:00")
            );
            assert_eq!(
                normalized_clean_value(0.583_333_333_333_333_4, format, system).as_deref(),
                Some("14:00")
            );
            assert_eq!(normalized_date(0.375, format, system), None);
        }
        assert_eq!(
            normalized_clean_value(42663.0, test_format(14, None), DateSystem::Excel1900)
                .as_deref(),
            Some("2016-10-20")
        );
    }

    #[test]
    fn clean_time_supports_builtins_am_pm_and_fractional_seconds() {
        for (id, value, expected) in [
            (18, 0.0, "12:00 AM"),
            (18, 0.5, "12:00 PM"),
            (19, 0.375, "09:00:00 AM"),
            (20, 0.375, "09:00"),
            (21, 0.375, "09:00:00"),
            (45, 0.375, "00:00"),
            (47, 0.375, "00:00.0"),
        ] {
            assert_eq!(
                normalized_time(value, test_format(id, None)).as_deref(),
                Some(expected),
                "{id}"
            );
        }
        for code in ["h:mm AM/PM", "hh:mm am/pm;@"] {
            assert_eq!(
                normalized_time(0.583_333_333_333_333_4, test_format(167, Some(code))).as_deref(),
                Some("02:00 PM")
            );
        }
        assert_eq!(
            normalized_time(0.375 + 1.25 / 86_400.0, test_format(167, Some("h:mm"))).as_deref(),
            Some("09:00:01.25")
        );
        assert_eq!(
            normalized_time(0.999999999, test_format(21, None)).as_deref(),
            Some("00:00:00")
        );
    }

    #[test]
    fn elapsed_hours_preserve_days_and_fractional_seconds() {
        for format in [test_format(46, None), test_format(167, Some("[h]:mm:ss"))] {
            assert_eq!(normalized_time(1.5, format).as_deref(), Some("36:00:00"));
            assert_eq!(
                normalized_time(1.5 + 0.125 / 86_400.0, format).as_deref(),
                Some("36:00:00.125")
            );
        }
        assert_eq!(
            normalized_time(1.5, test_format(167, Some("[h]:mm;@"))).as_deref(),
            Some("36:00")
        );
    }

    #[test]
    fn elapsed_units_distinguish_whole_unit_boundaries_from_the_preceding_serial() {
        for (code, units_per_day, whole, before, expected) in [
            ("[m]", 1440.0, 63.0, "62", "63"),
            ("[mm]", 1440.0, 13.0, "12", "13"),
            ("[h]", 24.0, 22.0, "21", "22"),
        ] {
            let format = test_format(167, Some(code));
            let boundary: f64 = whole / units_per_day;
            assert_eq!(
                normalized_time(boundary, format).as_deref(),
                Some(expected),
                "{code}"
            );
            assert_eq!(
                normalized_time(boundary - 1.0 / MILLIS_PER_DAY as f64, format).as_deref(),
                Some(before),
                "{code}"
            );
            assert_eq!(
                normalized_time(boundary.next_down(), format).as_deref(),
                Some(expected),
                "{code}"
            );
        }
    }

    #[test]
    fn second_display_rounds_hancell_midpoints_from_saved_milliseconds() {
        let midpoint = 0.00890625;
        for (code, before, at_boundary) in [
            ("[s]", "769", "770"),
            ("[m]:ss", "12:49", "12:50"),
            ("mm:ss", "12:49", "12:50"),
        ] {
            let format = test_format(167, Some(code));
            assert_eq!(
                normalized_time(midpoint, format).as_deref(),
                Some(at_boundary),
                "{code}"
            );
            assert_eq!(
                normalized_time(midpoint - 0.000_000_000_000_1, format).as_deref(),
                Some(at_boundary),
                "{code}"
            );
            assert_eq!(
                normalized_time(midpoint - 1.0 / MILLIS_PER_DAY as f64, format).as_deref(),
                Some(before),
                "{code}"
            );
        }
    }

    #[test]
    fn unsupported_time_formats_and_out_of_bounds_values_stay_raw() {
        for code in [
            "[Red]h:mm",
            "[>=1]h:mm",
            "h:mm;0",
            "h:mm;;;@",
            "[h]:mm AM/PM",
            "h:mm:ss.0000",
            "h:mm.0",
            "[$-409]h:mm",
            "mm",
            "0.00",
            "h:mm xyz",
        ] {
            assert_eq!(
                normalized_time(0.375, test_format(167, Some(code))),
                None,
                "{code}"
            );
        }
        for value in [-0.375, f64::NAN, f64::INFINITY, f64::MAX, 2_958_466.0] {
            assert_eq!(normalized_time(value, test_format(20, None)), None);
        }
        let mut format = test_format(20, None);
        format.applied = false;
        assert_eq!(normalized_time(0.375, format), None);
        format.applied = true;
        format.origin = NumberFormatOrigin::Unresolved;
        assert_eq!(normalized_time(0.375, format), None);
    }

    #[test]
    fn calendars_and_boundaries() {
        for (serial, expected) in [
            (1., "1900-01-01"),
            (59., "1900-02-28"),
            (61., "1900-03-01"),
            (17760., "1948-08-15"),
            (42663., "2016-10-20"),
            (2958465., "9999-12-31"),
        ] {
            assert_eq!(
                date(serial, DateSystem::Excel1900, None).as_deref(),
                Some(expected)
            );
        }
        assert!(
            date(60., DateSystem::Excel1900, None)
                .unwrap()
                .contains("fictitious")
        );
        assert_eq!(
            date(0., DateSystem::Excel1904, None).as_deref(),
            Some("1904-01-01")
        );
        assert_eq!(
            date(2957003., DateSystem::Excel1904, None).as_deref(),
            Some("9999-12-31")
        );
        for value in [-1., f64::INFINITY, f64::NAN, 2958466.] {
            assert!(date(value, DateSystem::Excel1900, None).is_none());
        }
        assert!(date(1., DateSystem::Unknown, None).is_none());
    }
    #[test]
    fn rounding_respects_the_real_calendar_around_excel_serial_sixty() {
        for (serial, system, expected) in [
            (
                59.999999988,
                DateSystem::Excel1900,
                "1900-02-28T23:59:59.999",
            ),
            (59.999999999, DateSystem::Excel1900, "1900-03-01T00:00:00"),
            (59.999999999, DateSystem::Excel1904, "1904-03-01T00:00:00"),
        ] {
            assert_eq!(
                date(serial, system, Some("yyyy-mm-dd hh:mm:ss")).as_deref(),
                Some(expected)
            );
        }
        assert_eq!(
            date(59.999999999, DateSystem::Excel1900, None).as_deref(),
            Some("1900-02-28")
        );
        assert!(
            date(
                60.999999999,
                DateSystem::Excel1900,
                Some("yyyy-mm-dd hh:mm:ss")
            )
            .unwrap()
            .contains("fictitious")
        );
        assert_eq!(
            date(
                42663.999999999,
                DateSystem::Excel1900,
                Some("yyyy-mm-dd hh:mm:ss")
            )
            .as_deref(),
            Some("2016-10-21T00:00:00")
        );
        assert!(
            date(
                2958465.999999999,
                DateSystem::Excel1900,
                Some("yyyy-mm-dd hh:mm:ss")
            )
            .is_none()
        );
    }

    #[test]
    fn conservative_custom_formats() {
        assert_eq!(
            date(42663.5, DateSystem::Excel1900, Some("yyyy-mm-dd hh:mm:ss")).as_deref(),
            Some("2016-10-20T12:00:00")
        );
        assert!(
            date(
                1.,
                DateSystem::Excel1900,
                Some("yyyy\"년\" mm\"월\" dd\"일\"")
            )
            .is_some()
        );
        for code in [
            "General",
            "0.00%",
            "$0.00",
            "[h]:mm",
            "hh:mm",
            "\"yyyy-mm-dd\" 0",
            "\\y\\m\\d",
            "yyyy-mm-dd;0",
            "[Red]yyyy-mm-dd",
            "yyyy-mm-dd\"",
        ] {
            assert!(
                date(1., DateSystem::Excel1900, Some(code)).is_none(),
                "{code}"
            );
        }
        assert!(date(1., DateSystem::Excel1900, Some(&"y".repeat(1025))).is_none());
    }
}
