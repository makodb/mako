//! Calendar and elapsed-time addition using the existing timezone database.
use crate::{parts, Part, TimeZone, ZoneKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Year,
    Quarter,
    Month,
    Week,
    Day,
    Hour,
    Minute,
    Second,
    Millisecond,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddError {
    AmountOutOfRange,
    DateOverflow,
    MillisecondOverflow { amount: i64, wrapped_total: i64 },
    Calendar,
}

pub fn add_date(
    milliseconds: i64,
    unit: Unit,
    amount: i64,
    zone: &TimeZone,
) -> Result<i64, AddError> {
    if unit == Unit::Millisecond {
        return milliseconds
            .checked_add(amount)
            .ok_or(AddError::MillisecondOverflow {
                amount,
                wrapped_total: milliseconds.wrapping_add(amount),
            });
    }
    let max_days = u64::MAX / 86_400_000 + 1;
    let max_years = max_days / 365 + 1;
    let bound = match unit {
        Unit::Year => max_years,
        Unit::Quarter => max_years * 4,
        Unit::Month => max_years * 12,
        Unit::Week => max_days / 7,
        Unit::Day => max_days,
        Unit::Hour => max_days * 24,
        Unit::Minute => max_days * 24 * 60,
        Unit::Second => max_days * 24 * 60 * 60,
        Unit::Millisecond => unreachable!(),
    };
    if amount.unsigned_abs() >= bound {
        return Err(AddError::AmountOutOfRange);
    }
    let mut interval = [0i64; 6];
    match unit {
        Unit::Year | Unit::Quarter | Unit::Month => {
            let input = parts(milliseconds, zone).ok_or(AddError::Calendar)?;
            let year = input.get(Part::Year);
            let month = input.get(Part::Month);
            let day = input.get(Part::DayOfMonth);
            let months = amount
                * match unit {
                    Unit::Year => 12,
                    Unit::Quarter => 3,
                    _ => 1,
                };
            let absolute = year * 12 + month - 1 + months;
            let target_year = absolute.div_euclid(12);
            let target_month = absolute.rem_euclid(12) + 1;
            let target_day = day.min(days_in_month(target_year, target_month));
            interval[2] =
                civil_day(target_year, target_month, target_day) - civil_day(year, month, day);
        }
        Unit::Week => interval[2] = amount * 7,
        Unit::Day => interval[2] = amount,
        Unit::Hour => interval[3] = amount,
        Unit::Minute => interval[4] = amount,
        Unit::Second => interval[5] = amount,
        Unit::Millisecond => unreachable!(),
    }
    let (name, fixed) = match &zone.0 {
        ZoneKind::Utc => (std::ptr::null(), 0),
        ZoneKind::Offset(seconds) => (std::ptr::null(), *seconds),
        ZoneKind::Named(name) => (name.as_ptr(), 0),
    };
    // These intervals are all whole seconds or calendar units. Keep the
    // remainder nonnegative on both sides of the epoch, including at -1 ms.
    let seconds = milliseconds.div_euclid(1000);
    let fraction = milliseconds.rem_euclid(1000);
    let mut result = 0i64;
    // SAFETY: The named zone CString outlives this call; the interval and result
    // point to six readable and one writable i64 slots. The adapter owns and
    // frees all timelib allocations and retains none of the supplied pointers.
    let status = unsafe {
        crate::mako_calendar_add_seconds(seconds, name, fixed, interval.as_ptr(), &mut result)
    };
    if status != 0 {
        return Err(AddError::Calendar);
    }
    // The product alone may cross i64::MIN even when the full instant fits.
    i64::try_from(i128::from(result) * 1000 + i128::from(fraction))
        .map_err(|_| AddError::DateOverflow)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if year.rem_euclid(4) == 0
            && (year.rem_euclid(100) != 0 || year.rem_euclid(400) == 0) =>
        {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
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
    fn whole_intervals_preserve_negative_epoch_fractions() {
        for zone in [
            TimeZone::utc(),
            TimeZone::offset(17100),
            TimeZone::offset(-19800),
        ] {
            for t in [-86400123, -1001, -999, -500, -1, 0, 1, 999] {
                for (unit, width) in [
                    (Unit::Second, 1000),
                    (Unit::Minute, 60000),
                    (Unit::Hour, 3600000),
                    (Unit::Day, 86400000),
                    (Unit::Week, 604800000),
                ] {
                    for n in [-1, 0, 1] {
                        assert_eq!(add_date(t, unit, n, &zone), Ok(t + n * width));
                    }
                }
            }
        }
        assert_eq!(
            add_date(-1, Unit::Year, 1, &TimeZone::utc()),
            Ok(31535999999)
        );
        for t in [i64::MIN, i64::MAX] {
            assert_eq!(add_date(t, Unit::Second, 0, &TimeZone::utc()), Ok(t));
        }
        for (t, n) in [(i64::MIN, -1), (i64::MAX, 1)] {
            assert_eq!(
                add_date(t, Unit::Second, n, &TimeZone::utc()),
                Err(AddError::DateOverflow)
            );
        }
    }

    #[test]
    fn addition_matches_reference_dates_and_overflows() {
        for (index, line) in include_str!("../tests/fixtures/arithmetic.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let f: Vec<_> = line.split('\t').collect();
            assert_eq!(f.len(), 7);
            let unit = match f[1] {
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
            let amount = f[2].parse().unwrap();
            let zone = match f[3] {
                "utc" => TimeZone::utc(),
                "offset" => TimeZone::offset(f[4].parse().unwrap()),
                "named" => TimeZone::named(f[4]).unwrap(),
                _ => panic!("fixture zone"),
            };
            let expected = match f[5] {
                "date" => Ok(f[6].parse().unwrap()),
                "amount" => Err(AddError::AmountOutOfRange),
                "overflow" => Err(AddError::DateOverflow),
                "millisecond" => Err(AddError::MillisecondOverflow {
                    amount,
                    wrapped_total: f[6].parse().unwrap(),
                }),
                _ => panic!("fixture result"),
            };
            assert_eq!(
                add_date(f[0].parse().unwrap(), unit, amount, &zone),
                expected,
                "fixture {index}: {line}"
            );
        }
    }
}
