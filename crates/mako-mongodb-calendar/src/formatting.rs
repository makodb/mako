//! Byte-preserving calendar formatting. Expression validation stays in the server.
use crate::{parts, Part, TimeZone};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatError {
    ComponentOutOfRange(i64),
    InvalidFormat,
    Calendar,
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Format an instant using the supported percent specifiers. Literal bytes,
/// including NUL and invalid UTF-8, are copied without interpreting them.
pub fn format_date(
    milliseconds: i64,
    format: &[u8],
    zone: &TimeZone,
) -> Result<Vec<u8>, FormatError> {
    let parts = parts(milliseconds, zone).ok_or(FormatError::Calendar)?;
    let mut output = Vec::new();
    let mut offset = None;
    let mut bytes = format.iter().copied();
    while let Some(byte) = bytes.next() {
        if byte != b'%' {
            output.push(byte);
            continue;
        }
        let specifier = bytes.next().ok_or(FormatError::InvalidFormat)?;
        let numeric = match specifier {
            b'Y' => Some((Part::Year, 4)),
            b'm' => Some((Part::Month, 2)),
            b'd' => Some((Part::DayOfMonth, 2)),
            b'w' => Some((Part::DayOfWeek, 1)),
            b'j' => Some((Part::DayOfYear, 3)),
            b'H' => Some((Part::Hour, 2)),
            b'M' => Some((Part::Minute, 2)),
            b'S' => Some((Part::Second, 2)),
            b'L' => Some((Part::Millisecond, 3)),
            b'U' => Some((Part::Week, 2)),
            b'u' => Some((Part::IsoDayOfWeek, 1)),
            b'V' => Some((Part::IsoWeek, 2)),
            b'G' => Some((Part::IsoWeekYear, 4)),
            _ => None,
        };
        if let Some((part, width)) = numeric {
            padded(&mut output, parts.get(part), width)?;
            continue;
        }
        match specifier {
            b'%' => output.push(b'%'),
            b'b' | b'B' => {
                let month = parts.get(Part::Month);
                let name = MONTHS
                    .get((month - 1) as usize)
                    .ok_or(FormatError::Calendar)?
                    .as_bytes();
                output.extend_from_slice(if specifier == b'b' { &name[..3] } else { name });
            }
            b'z' | b'Z' => {
                let seconds = match offset {
                    Some(seconds) => seconds,
                    None => {
                        let seconds = zone.offset_at(milliseconds).ok_or(FormatError::Calendar)?;
                        offset = Some(seconds);
                        seconds
                    }
                };
                if specifier == b'Z' {
                    output.extend_from_slice((seconds / 60).to_string().as_bytes());
                } else {
                    let seconds = i64::from(seconds);
                    output.push(if seconds < 0 { b'-' } else { b'+' });
                    padded(&mut output, (seconds / 3600).abs(), 2)?;
                    padded(&mut output, (seconds / 60).abs() % 60, 2)?;
                }
            }
            _ => return Err(FormatError::InvalidFormat),
        }
    }
    Ok(output)
}

fn padded(output: &mut Vec<u8>, value: i64, width: usize) -> Result<(), FormatError> {
    if !(0..=9999).contains(&value) {
        return Err(FormatError::ComponentOutOfRange(value));
    }
    let text = value.to_string();
    output.extend(std::iter::repeat_n(b'0', width.saturating_sub(text.len())));
    output.extend_from_slice(text.as_bytes());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(hex: &str) -> Vec<u8> {
        hex.as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }

    #[test]
    fn formatting_matches_reference_values_and_range_errors() {
        for (index, line) in include_str!("../tests/fixtures/to_string.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let fields: Vec<_> = line.split('\t').collect();
            assert_eq!(fields.len(), 6);
            let zone = match fields[2] {
                "utc" => TimeZone::utc(),
                "offset" => TimeZone::offset(fields[3].parse().unwrap()),
                "named" => TimeZone::named(fields[3]).unwrap(),
                _ => panic!("unknown fixture timezone"),
            };
            let expected = match fields[4] {
                "string" => Ok(bytes(fields[5])),
                "range" => Err(FormatError::ComponentOutOfRange(fields[5].parse().unwrap())),
                _ => panic!("unknown fixture result"),
            };
            assert_eq!(
                format_date(fields[0].parse().unwrap(), &bytes(fields[1]), &zone),
                expected,
                "fixture {index}: {line}"
            );
        }
    }
}
