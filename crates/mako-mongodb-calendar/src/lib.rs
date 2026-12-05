//! Calendar calculations on signed millisecond timestamps.
//! BSON coercion, numeric offset syntax and expression errors belong to the server.
use std::ffi::{c_char, CString};

unsafe extern "C" {
    fn mako_calendar_zone_valid(name: *const c_char) -> i32;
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
}
