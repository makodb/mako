//! Calendar calculations on signed millisecond timestamps.
//! BSON coercion, numeric offset syntax and expression errors belong to the server.
use std::ffi::{c_char, CString};

mod truncation;
pub use truncation::{truncate_date, TruncError};

mod difference;
pub use difference::{diff_dates, DiffError};

mod arithmetic;
pub use arithmetic::{add_date, AddError, Unit};

mod formatting;
pub use formatting::{format_date, FormatError};

mod parsing;
pub use parsing::{from_string, ParseDiagnostic, ParseError};

unsafe extern "C" {
    fn mako_calendar_add_interval(
        milliseconds: i64,
        zone: *const c_char,
        fixed_offset: i32,
        interval: *const i64,
        output: *mut i64,
    ) -> i32;
    fn mako_calendar_offset(
        milliseconds: i64,
        zone: *const c_char,
        fixed_offset: i32,
        output: *mut i32,
    ) -> i32;
    fn mako_calendar_zone_valid(name: *const c_char) -> i32;
    fn mako_calendar_from_parts(
        parts: *const i64,
        iso: i32,
        zone: *const c_char,
        offset: i32,
        output: *mut i64,
    ) -> i32;
    fn mako_calendar_parts(
        milliseconds: i64,
        zone: *const c_char,
        offset: i32,
        output: *mut i64,
    ) -> i32;
}

#[derive(Clone, Debug)]
enum ZoneKind {
    Utc,
    Offset(i32),
    Named(CString),
}

#[derive(Clone, Debug)]
pub struct TimeZone(ZoneKind);

impl TimeZone {
    pub fn is_utc(&self) -> bool {
        matches!(&self.0, ZoneKind::Utc | ZoneKind::Offset(0))
    }

    /// Offset lookup truncates subsecond timestamps toward zero. Extraction
    /// of calendar fields floors negative timestamps independently.
    pub fn offset_at(&self, milliseconds: i64) -> Option<i32> {
        let (name, fixed) = match &self.0 {
            ZoneKind::Utc => (std::ptr::null(), 0),
            ZoneKind::Offset(seconds) => (std::ptr::null(), *seconds),
            ZoneKind::Named(name) => (name.as_ptr(), 0),
        };
        let mut output = 0;
        // SAFETY: Named zones own a live terminated CString; output is one
        // writable i32. The adapter keeps no pointers and frees its zone data.
        let status = unsafe { mako_calendar_offset(milliseconds, name, fixed, &mut output) };
        (status == 0).then_some(output)
    }

    pub const fn utc() -> Self {
        Self(ZoneKind::Utc)
    }

    pub const fn offset(seconds: i32) -> Self {
        Self(ZoneKind::Offset(seconds))
    }

    pub fn named(name: &str) -> Option<Self> {
        let name = CString::new(name).ok()?;
        // SAFETY: The live CString supplies a terminated identifier. The C
        // function only reads it and the immutable built-in timezone index.
        let valid = unsafe { mako_calendar_zone_valid(name.as_ptr()) };
        (valid == 1).then_some(Self(ZoneKind::Named(name)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Part {
    Year,
    Month,
    DayOfMonth,
    DayOfWeek,
    DayOfYear,
    Hour,
    Minute,
    Second,
    Millisecond,
    Week,
    IsoDayOfWeek,
    IsoWeek,
    IsoWeekYear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parts([i64; 13]);

impl Parts {
    pub fn get(&self, part: Part) -> i64 {
        self.0[part as usize]
    }
}

pub fn parts(milliseconds: i64, zone: &TimeZone) -> Option<Parts> {
    let (name, offset) = match &zone.0 {
        ZoneKind::Utc => (std::ptr::null(), 0),
        ZoneKind::Offset(seconds) => (std::ptr::null(), *seconds),
        ZoneKind::Named(name) => (name.as_ptr(), 0),
    };
    let mut output = [0; 13];
    // SAFETY: A non-null name is a live, validated CString. The output points
    // to thirteen writable i64 values, matching the fixed C bridge layout.
    // The bridge retains no pointers and frees its per-call calendar objects.
    let status = unsafe { mako_calendar_parts(milliseconds, name, offset, output.as_mut_ptr()) };
    (status == 0).then_some(Parts(output))
}

/// Failure at the calendar boundary. BSON validation stays in the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConstructionError {
    InvalidInput,
    InvalidZone,
    Allocation,
    Overflow,
    Internal,
}

/// Construct milliseconds from year/month/day/hour/minute/second/millisecond.
/// In ISO mode the first three fields are week-year, week and weekday.
/// Calendar fields are bounded before the C library can normalize them.
pub fn from_parts(parts: [i64; 7], iso: bool, zone: &TimeZone) -> Result<i64, ConstructionError> {
    let (name, offset) = match &zone.0 {
        ZoneKind::Utc => (std::ptr::null(), 0),
        ZoneKind::Offset(seconds) => (std::ptr::null(), *seconds),
        ZoneKind::Named(name) => (name.as_ptr(), 0),
    };
    let mut output = 0;
    // SAFETY: The array contains seven live i64 values and output points to
    // one writable i64. A non-null name belongs to a live, validated CString.
    // The bridge checks calendar bounds before calling timelib, retains no
    // pointers and frees its per-call objects on every return path.
    let status = unsafe {
        mako_calendar_from_parts(parts.as_ptr(), i32::from(iso), name, offset, &mut output)
    };
    match status {
        0 => Ok(output),
        1 => Err(ConstructionError::InvalidZone),
        2 => Err(ConstructionError::Allocation),
        3 => Err(ConstructionError::Overflow),
        4 => Err(ConstructionError::InvalidInput),
        _ => Err(ConstructionError::Internal),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendars_match_captured_reference_parts() {
        for (index, line) in include_str!("../tests/fixtures/parts.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let fields: Vec<_> = line.split('\t').collect();
            assert_eq!(fields.len(), 16);
            let zone = match fields[1] {
                "utc" => TimeZone::utc(),
                "offset" => TimeZone::offset(fields[2].parse().unwrap()),
                "named" => TimeZone::named(fields[2]).expect("captured timezone"),
                _ => panic!("unknown fixture timezone"),
            };
            let actual = parts(fields[0].parse().unwrap(), &zone).unwrap();
            let expected: [i64; 13] =
                std::array::from_fn(|part| fields[part + 3].parse::<i64>().unwrap());
            assert_eq!(actual.0, expected, "fixture {index}: {line}");
        }
    }

    #[test]
    fn named_zones_require_exact_identifiers() {
        assert!(TimeZone::named("UTC").is_some());
        assert!(TimeZone::named("America/New_York").is_some());
        for name in ["utc", "america/new_york", "UTC\0x", "", "bad-zone"] {
            assert!(TimeZone::named(name).is_none(), "{name:?}");
        }
    }

    #[test]
    fn constructed_dates_match_reference_captures() {
        for (index, line) in include_str!("../tests/fixtures/from_parts.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let fields: Vec<_> = line.split('\t').collect();
            assert_eq!(fields.len(), 12);
            let input: [i64; 7] = std::array::from_fn(|part| fields[part].parse().unwrap());
            let iso = match fields[7] {
                "0" => false,
                "1" => true,
                _ => panic!("fixture ISO flag"),
            };
            let zone = match fields[8] {
                "utc" => TimeZone::utc(),
                "offset" => TimeZone::offset(fields[9].parse().unwrap()),
                "named" => TimeZone::named(fields[9]).expect("captured timezone"),
                _ => panic!("fixture timezone"),
            };
            let expected = match fields[10] {
                "date" => Ok(fields[11].parse().unwrap()),
                "overflow" => {
                    assert_eq!(fields[11], "159");
                    Err(ConstructionError::Overflow)
                }
                _ => panic!("fixture result"),
            };
            assert_eq!(
                from_parts(input, iso, &zone),
                expected,
                "fixture {index}: {line}"
            );
        }
    }

    #[test]
    fn constructor_rejects_unbounded_calendar_fields() {
        for iso in [false, true] {
            for (position, values) in [
                (0, [i64::MIN, 0, 10_000, i64::MAX]),
                (1, [i64::MIN, -32_769, 32_768, i64::MAX]),
                (2, [i64::MIN, -32_769, 32_768, i64::MAX]),
                (3, [i64::MIN, -32_769, 32_768, i64::MAX]),
                (4, [i64::MIN, -32_769, 32_768, i64::MAX]),
            ] {
                for value in values {
                    let mut input = [2020, 1, 1, 0, 0, 0, 0];
                    input[position] = value;
                    assert_eq!(
                        from_parts(input, iso, &TimeZone::utc()),
                        Err(ConstructionError::InvalidInput)
                    );
                }
            }
            for position in [5, 6] {
                for value in [i64::MIN, i64::MAX] {
                    let mut input = [2020, 1, 1, 0, 0, 0, 0];
                    input[position] = value;
                    assert_eq!(
                        from_parts(input, iso, &TimeZone::utc()),
                        Err(ConstructionError::Overflow)
                    );
                }
            }
        }
    }
}
