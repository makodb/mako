//! Calendar parsing for conversion expressions uses UTC unless an offset is present.
use super::{error, Result};
use bson::DateTime;
use pcre2::bytes::Regex;
use std::sync::OnceLock;
#[path = "expression_cast_zones.rs"]
mod zones;

macro_rules! captures {
    ($pattern:literal,$text:expr) => {{
        static PATTERN: OnceLock<Regex> = OnceLock::new();
        parts(
            PATTERN.get_or_init(|| Regex::new($pattern).expect("constant date pattern")),
            $text,
        )
    }};
}

fn parts<'a>(pattern: &Regex, text: &'a str) -> Option<Vec<&'a str>> {
    let matched = pattern.captures(text.as_bytes()).ok()??;
    (0..pattern.captures_len())
        .map(|index| {
            matched
                .get(index)
                .map_or(Some(""), |part| std::str::from_utf8(part.as_bytes()).ok())
        })
        .collect()
}

fn number(text: &str) -> Result<i64> {
    text.parse().map_err(|_| error(241))
}
fn year(text: &str) -> Result<i64> {
    let value = number(text)?;
    Ok(if text.len() < 4 && value < 100 {
        value + if value < 70 { 2000 } else { 1900 }
    } else {
        value
    })
}
fn leap(year: i64) -> bool {
    year.rem_euclid(4) == 0 && (year.rem_euclid(100) != 0 || year.rem_euclid(400) == 0)
}
fn days(year: i64, month: i64, day: i64) -> Result<i64> {
    let length = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 28 + i64::from(leap(year)),
        _ => return Err(error(241)),
    };
    if !(1..=length).contains(&day) {
        return Err(error(241));
    }
    if year.unsigned_abs() > 10_000_000 {
        return Err(error(159));
    }
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let within = year.rem_euclid(400);
    let month = month + if month > 2 { -3 } else { 9 };
    Ok(
        era * 146097 + within * 365 + within / 4 - within / 100 + (153 * month + 2) / 5 + day
            - 1
            - 719468,
    )
}
fn month(text: &str) -> Option<i64> {
    let text = text.to_ascii_lowercase();
    [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ]
    .iter()
    .position(|name| text == *name || text == name[..3])
    .map(|n| n as i64 + 1)
}

pub(super) fn parse(text: &str) -> Result<DateTime> {
    let text = text.trim_matches(|c: char| c.is_ascii_whitespace());
    if let Some(parts) = captures!(r"^@([+-]?\d+)(?:\.(\d{1,6}))?$", text) {
        let seconds = number(parts[1])?;
        let micros = fraction(parts[2]);
        return timestamp(
            seconds,
            if parts[1].starts_with('-') {
                -micros
            } else {
                micros
            },
        );
    }
    let (text, weekday) = if let Some((first, rest)) = text.split_once(' ') {
        let first = first.trim_end_matches(',').to_ascii_lowercase();
        let weekdays = [
            "monday",
            "tuesday",
            "wednesday",
            "thursday",
            "friday",
            "saturday",
            "sunday",
        ];
        let weekday = weekdays
            .iter()
            .position(|name| first == *name || first == name[..3]);
        (if weekday.is_some() { rest } else { text }, weekday)
    } else {
        (text, None)
    };
    if let Some(p) = captures!(r"^(\d{2})(\d{2})(\d{1,4}-\d{1,2}-\d{1,2})(.*?)$", text) {
        let day = calendar_days(p[3])?;
        let hour = number(p[1])?;
        let minute = number(p[2])?;
        let micros = if hour <= 24 && minute <= 59 {
            if hour == 24 {
                return Err(error(241));
            }
            (hour * 3600 + minute * 60) * 1_000_000 - 9_999_999
        } else {
            0
        };
        return timestamp(day * 86400 - offset(p[4].trim())?, micros);
    }
    let (calendar, time, zone, meridian, separator) =
        if let Some((calendar, zone)) = calendar_zone(text) {
            (calendar, "", zone, None, "")
        } else if let Some(p) = captures!(
            r"^(\d{1,2}[:.]\d{1,2}(?:[:.]\d{1,2}(?:\.\d+)?)?|\d{4}|\d{6}) +(.+)$",
            text
        )
        .filter(|p| calendar_zone(p[2]).is_some())
        {
            let (calendar, zone) = calendar_zone(p[2]).unwrap();
            (calendar, p[1], zone, None, " ")
        } else if let Some(p) = captures!(
            r"^(.*?) +(\d{1,2}(?::\d{1,2}(?::\d{2})?)?) *([AaPp]\.?[Mm]\.?)(?:[ \t]+(.*))?$",
            text
        ) {
            (p[1], p[2], p[4], Some(p[3]), " ")
        } else if let Some(p) = captures!(
            r"^(.*?)([Tt ]+)(\d{1,2}[:.]\d{1,2}(?:[:.]\d{1,2}(?:\.\d+)?)?)\s*(.*?)$",
            text
        ) {
            (p[1], p[3], p[4], None, p[2])
        } else if let Some(p) = captures!(r"^(.*?)([Tt ]+)(\d{6}|\d{4})(.*?)$", text) {
            (p[1], p[3], p[4], None, p[2])
        } else if let Some(p) = captures!(r"^(.*?)([Tt])(\d{1,2})(.*?)$", text) {
            (p[1], p[3], p[4], None, p[2])
        } else if let Some(p) = captures!(
            r"^(\d{1,2}[:.]\d{1,2}(?:[:.]\d{1,2}(?:\.\d+)?)?|\d{4}|\d{6}) +(.+)$",
            text
        ) {
            (p[2], p[1], "", None, " ")
        } else {
            (text, "", "", None, "")
        };
    // Combined XML-RPC/WDDX forms consume their time before a separate fraction.
    if separator == "T"
        && time.matches([':', '.']).count() >= 3
        && (captures!(r"^\d{8}$", calendar).is_some()
            || (captures!(r"^\d{4}-\d{1,2}-\d{1,2}$", calendar).is_some() && calendar.len() != 10))
    {
        return Err(error(241));
    }
    let mut day = calendar_days(calendar)?;
    if let Some(weekday) = weekday {
        day += (weekday as i64 - (day + 3).rem_euclid(7)).rem_euclid(7);
    }
    let micros = time_micros(time, meridian)?;
    let offset = offset(zone)?;
    let seconds = day
        .checked_mul(86400)
        .and_then(|v| v.checked_sub(offset))
        .ok_or_else(|| error(159))?;
    timestamp(seconds, micros)
}

fn timestamp(seconds: i64, micros: i64) -> Result<DateTime> {
    seconds
        .checked_mul(1_000_000)
        .and_then(|v| v.checked_add(micros))
        .map(|v| DateTime::from_millis(v / 1000))
        .ok_or_else(|| error(159))
}

fn calendar_zone(text: &str) -> Option<(&str, &str)> {
    if calendar_days(text).is_ok() {
        return Some((text, ""));
    }
    let p = captures!(
        r"^(.*?)(?:\s*)((?:GMT)?[+-]\d{1,6}(?::\d{1,2}){0,2}|\(?[A-Za-z]{1,6}\)?)$",
        text
    )?;
    if p[2].starts_with('-') && captures!(r"^\d{4}-\d{1,2}$", p[1]).is_some() {
        return None;
    }
    calendar_days(p[1]).ok().map(|_| (p[1], p[2]))
}

fn calendar_days(text: &str) -> Result<i64> {
    if let Some(p) = captures!(r"^([+-]\d{4,19}|\d{1,4})-(\d{1,2})(?:-(\d{1,2}))?$", text) {
        return days(
            year(p[1])?,
            number(p[2])?,
            if p[3].is_empty() { 1 } else { number(p[3])? },
        );
    }
    if let Some(p) = captures!(r"^(\d{4})[/](\d{1,2})[/](\d{1,2})$", text) {
        return days(number(p[1])?, number(p[2])?, number(p[3])?);
    }
    if let Some(p) = captures!(r"^(\d{1,2})/(\d{1,2})/(\d{2}|\d{4})$", text) {
        return days(year(p[3])?, number(p[1])?, number(p[2])?);
    }
    if let Some(p) = captures!(r"^(\d{1,2})\.(\d{1,2})\.(\d{2}|\d{4})$", text) {
        return days(year(p[3])?, number(p[2])?, number(p[1])?);
    }
    if let Some(p) = captures!(r"^(\d{4})(\d{2})(\d{2})$", text) {
        return days(number(p[1])?, number(p[2])?, number(p[3])?);
    }
    if let Some(p) = captures!(r"^(\d{4})-?(\d{3})$", text) {
        let y = number(p[1])?;
        let d = number(p[2])?;
        if !(1..=31).contains(&d) {
            return Err(error(241));
        }
        return Ok(days(y, 1, 1)? + d - 1);
    }
    if let Some(p) = captures!(r"^(\d{4})-?[Ww](\d{2})(?:-?(\d))?$", text) {
        let y = number(p[1])?;
        let week = number(p[2])?;
        let weekday = if p[3].is_empty() { 1 } else { number(p[3])? };
        if !(1..=53).contains(&week) || !(0..=7).contains(&weekday) {
            return Err(error(241));
        }
        let jan4 = days(y, 1, 4)?;
        return Ok(jan4 - (jan4 + 3).rem_euclid(7) + (week - 1) * 7 + weekday - 1);
    }
    if let Some(p) = captures!(
        r"^([A-Za-z]+)[ .-]*(\d{1,2})(?:st|nd|rd|th)?,?[ .-]+(\d{1,4})$",
        text
    ) {
        return days(
            year(p[3])?,
            month(p[1]).ok_or_else(|| error(241))?,
            number(p[2])?,
        );
    }
    if let Some(p) = captures!(r"^([A-Za-z]+)[ .-]*(\d{4})$", text) {
        return days(year(p[2])?, month(p[1]).ok_or_else(|| error(241))?, 1);
    }
    if let Some(p) = captures!(
        r"^(\d{1,2})(?:st|nd|rd|th)?[ .-]*([A-Za-z]+)[ .-]*(\d{1,4})$",
        text
    ) {
        return days(
            year(p[3])?,
            month(p[2]).ok_or_else(|| error(241))?,
            number(p[1])?,
        );
    }
    if let Some(p) = captures!(r"^(\d{4})[ .-]*([A-Za-z]+)$", text) {
        return days(year(p[1])?, month(p[2]).ok_or_else(|| error(241))?, 1);
    }
    Err(error(241))
}

fn fraction(text: &str) -> i64 {
    let mut digits = text.bytes();
    (0..6).fold(0, |value, _| {
        value * 10 + i64::from(digits.next().unwrap_or(b'0') - b'0')
    })
}
fn time_micros(text: &str, meridian: Option<&str>) -> Result<i64> {
    if text.is_empty() {
        return Ok(0);
    }
    let components = text.split([':', '.']).collect::<Vec<_>>();
    let (components, fractional) = if components.len() == 4 {
        (
            components[..3]
                .iter()
                .map(|v| number(v))
                .collect::<Result<Vec<_>>>()?,
            fraction(components[3]),
        )
    } else if components.len() == 1 && matches!(text.len(), 4 | 6) {
        (
            text.as_bytes()
                .chunks_exact(2)
                .map(|v| number(std::str::from_utf8(v).unwrap()))
                .collect::<Result<Vec<_>>>()?,
            if text.len() == 4 { -9_999_999 } else { 0 },
        )
    } else {
        (
            components
                .iter()
                .map(|v| number(v))
                .collect::<Result<Vec<_>>>()?,
            0,
        )
    };
    let mut hour = components[0];
    if let Some(meridian) = meridian {
        if !(1..=12).contains(&hour) {
            return Err(error(241));
        }
        hour = hour % 12
            + if meridian.starts_with(['p', 'P']) {
                12
            } else {
                0
            };
    }
    let minute = components.get(1).copied().unwrap_or(0);
    let second = components.get(2).copied().unwrap_or(0);
    if hour > 23 || minute > 59 || second > 59 {
        return Err(error(241));
    }
    Ok((hour * 3600 + minute * 60 + second) * 1_000_000 + fractional)
}

fn offset(text: &str) -> Result<i64> {
    let lower = text.trim_matches(['(', ')']).to_ascii_lowercase();
    if lower.is_empty() || matches!(lower.as_str(), "utc" | "gmt") {
        return Ok(0);
    }
    if let Some(offset) = zones::offset(&lower) {
        return Ok(offset);
    }
    if let Some(p) = captures!(
        r"^(?:GMT)?([+-])(\d{1,2})(?::?(\d{1,2}))?(?::?(\d{2}))?$",
        text
    ) {
        let hours = number(p[2])?;
        let minutes = if p[3].is_empty() { 0 } else { number(p[3])? };
        let seconds = if p[4].is_empty() { 0 } else { number(p[4])? };
        if hours > 24 || minutes > 59 || seconds > 60 {
            return Err(error(241));
        }
        return Ok((hours * 3600 + minutes * 60 + seconds) * if p[1] == "-" { -1 } else { 1 });
    }
    Err(error(241))
}
