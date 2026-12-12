//! Date bins anchored to local midnight at the beginning of 2000.
use crate::{add_date, diff_dates, AddError, TimeZone, Unit};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TruncError {
    InvalidBin,
    ShiftOverflow,
    ResultOverflow,
    BinOverflow,
    DistanceOverflow,
    UnsupportedBin,
    Add { amount: i64, error: AddError },
    Calendar,
}

pub fn truncate_date(
    milliseconds: i64,
    unit: Unit,
    bin_size: u64,
    zone: &TimeZone,
    first_day: u8,
) -> Result<i64, TruncError> {
    if bin_size == 0 {
        return Err(TruncError::InvalidBin);
    }
    let anchor = 946_684_800_000i64;
    let offset = zone.offset_at(anchor).ok_or(TruncError::Calendar)?;
    let mut reference = anchor - i64::from(offset) * 1000;
    if unit == Unit::Week {
        if !(1..=7).contains(&first_day) {
            return Err(TruncError::Calendar);
        }
        // January 1, 2000 was Saturday. The weekly origin is the first
        // requested weekday on or after that date, as in the reference.
        let days = (i64::from(first_day) - 6).rem_euclid(7);
        reference += days * 86_400_000;
    }
    let scale = match unit {
        Unit::Millisecond => Some(1),
        Unit::Second => Some(1000),
        Unit::Minute => Some(60_000),
        Unit::Hour => Some(3_600_000),
        _ => None,
    };
    if let Some(scale) = scale {
        let width = bin_size
            .checked_mul(scale)
            .and_then(|width| i64::try_from(width).ok())
            .ok_or(TruncError::BinOverflow)?;
        let shifted = milliseconds
            .checked_sub(reference)
            .ok_or(TruncError::ShiftOverflow)?;
        return milliseconds
            .checked_sub(shifted.rem_euclid(width))
            .ok_or(TruncError::ResultOverflow);
    }
    if bin_size > 100_000_000_000 {
        return Err(TruncError::UnsupportedBin);
    }
    let distance = diff_dates(reference, milliseconds, unit, zone, first_day)
        .map_err(|_| TruncError::Calendar)?;
    let amount = distance
        .checked_sub(distance.rem_euclid(bin_size as i64))
        .ok_or(TruncError::DistanceOverflow)?;
    add_date(reference, unit, amount, zone).map_err(|error| TruncError::Add { amount, error })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn truncation_matches_reference_bins_and_overflows() {
        for (index, line) in include_str!("../tests/fixtures/truncation.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let f: Vec<_> = line.split('\t').collect();
            assert_eq!(f.len(), 8);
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
            let zone = match f[3] {
                "utc" => TimeZone::utc(),
                "offset" => TimeZone::offset(f[4].parse().unwrap()),
                "named" => TimeZone::named(f[4]).unwrap(),
                _ => panic!("fixture zone"),
            };
            let result = truncate_date(
                f[0].parse().unwrap(),
                unit,
                f[2].parse().unwrap(),
                &zone,
                f[5].parse().unwrap(),
            );
            let actual = match result {
                Ok(value) => ("date", value.to_string()),
                Err(failure) => (
                    "error",
                    match failure {
                        TruncError::ShiftOverflow => "5439000".into(),
                        TruncError::ResultOverflow => "5439001".into(),
                        TruncError::BinOverflow => "5439002".into(),
                        TruncError::DistanceOverflow => "5439004".into(),
                        TruncError::UnsupportedBin => "5439006".into(),
                        TruncError::Add {
                            amount,
                            error: AddError::AmountOutOfRange,
                        } => format!("5976500:{amount}"),
                        TruncError::Add {
                            error: AddError::DateOverflow,
                            ..
                        } => "5166406".into(),
                        _ => panic!("unexpected truncation failure: {failure:?}"),
                    },
                ),
            };
            assert_eq!(
                (actual.0, actual.1.as_str()),
                (f[6], f[7]),
                "fixture {index}: {line}"
            );
        }
    }
}
