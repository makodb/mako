//! Counts calendar boundaries, including offset changes in sub-day units.
use crate::{parts, Part, Parts, TimeZone, Unit};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffError {
    Overflow,
    Calendar,
}

/// Weekdays use ISO numbering, Monday 1 through Sunday 7.
pub fn diff_dates(
    start: i64,
    end: i64,
    unit: Unit,
    zone: &TimeZone,
    first_day: u8,
) -> Result<i64, DiffError> {
    if unit == Unit::Millisecond {
        return end.checked_sub(start).ok_or(DiffError::Overflow);
    }
    if !(1..=7).contains(&first_day) {
        return Err(DiffError::Calendar);
    }
    let a = parts(start, zone).ok_or(DiffError::Calendar)?;
    let b = parts(end, zone).ok_or(DiffError::Calendar)?;
    let years = b.get(Part::Year) - a.get(Part::Year);
    let days = day(&b) - day(&a);
    let hours = days * 24 + b.get(Part::Hour) - a.get(Part::Hour);
    let minutes = hours * 60 + b.get(Part::Minute) - a.get(Part::Minute);
    let offset_change = offset(&a, start) - offset(&b, end);
    Ok(match unit {
        Unit::Year => years,
        Unit::Quarter => years * 4 + (b.get(Part::Month) - 1) / 3 - (a.get(Part::Month) - 1) / 3,
        Unit::Month => years * 12 + b.get(Part::Month) - a.get(Part::Month),
        Unit::Week => {
            let weekday =
                |p: &Parts| (p.get(Part::IsoDayOfWeek) - i64::from(first_day)).rem_euclid(7);
            (days + weekday(&a) - weekday(&b)) / 7
        }
        Unit::Day => days,
        Unit::Hour => hours + offset_change / 3600,
        Unit::Minute => minutes + offset_change / 60,
        Unit::Second => minutes * 60 + b.get(Part::Second) - a.get(Part::Second) + offset_change,
        Unit::Millisecond => unreachable!(),
    })
}

fn day(parts: &Parts) -> i64 {
    civil_day(
        parts.get(Part::Year),
        parts.get(Part::Month),
        parts.get(Part::DayOfMonth),
    )
}

fn offset(parts: &Parts, milliseconds: i64) -> i64 {
    // Derive the offset from the same local calendar instant. The formatter's
    // independent offset lookup truncates negative fractional seconds instead.
    (day(parts) - civil_day(1970, 1, 1)) * 86400
        + parts.get(Part::Hour) * 3600
        + parts.get(Part::Minute) * 60
        + parts.get(Part::Second)
        - milliseconds.div_euclid(1000)
}

fn civil_day(year: i64, month: i64, day: i64) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let within = year.rem_euclid(400);
    let month = month + if month > 2 { -3 } else { 9 };
    era * 146097 + within * 365 + within / 4 - within / 100 + (153 * month + 2) / 5 + day - 1
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn differences_match_reference_boundaries_and_overflow() {
        for (index, line) in include_str!("../tests/fixtures/difference.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let f: Vec<_> = line.split('\t').collect();
            assert_eq!(f.len(), 8);
            let unit = match f[2] {
                "year" => Unit::Year,
                "quarter" => Unit::Quarter,
                "month" => Unit::Month,
                "week" => Unit::Week,
                "day" => Unit::Day,
                "hour" => Unit::Hour,
                "minute" => Unit::Minute,
                "second" => Unit::Second,
                "millisecond" => Unit::Millisecond,
                _ => panic!("fixture unit"),
            };
            let zone = match f[3] {
                "utc" => TimeZone::utc(),
                "offset" => TimeZone::offset(f[4].parse().unwrap()),
                "named" => TimeZone::named(f[4]).unwrap(),
                _ => panic!("fixture zone"),
            };
            let expected = match f[6] {
                "integer" => Ok(f[7].parse().unwrap()),
                "overflow" => Err(DiffError::Overflow),
                _ => panic!("fixture result"),
            };
            assert_eq!(
                diff_dates(
                    f[0].parse().unwrap(),
                    f[1].parse().unwrap(),
                    unit,
                    &zone,
                    f[5].parse().unwrap()
                ),
                expected,
                "fixture {index}: {line}"
            );
        }
    }
}
