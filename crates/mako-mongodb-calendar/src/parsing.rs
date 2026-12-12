//! Byte-preserving date parsing through an owned timelib parse result.
use super::{TimeZone, ZoneKind};
use std::ffi::{c_char, c_void, CStr};
use std::ptr::NonNull;

unsafe extern "C" {
    fn mako_parse_create(input: *const c_char, length: usize, format: *const c_char)
        -> *mut c_void;
    fn mako_parse_free(parsed: *mut c_void);
    fn mako_parse_error_count(parsed: *const c_void, warnings: i32) -> i32;
    fn mako_parse_error(
        parsed: *const c_void,
        warnings: i32,
        index: i32,
        code: *mut i32,
        position: *mut i32,
        character: *mut u8,
    ) -> *const c_char;
    fn mako_parse_abbreviation(parsed: *const c_void) -> *const c_char;
    fn mako_parse_microseconds(parsed: *const c_void) -> i64;
    fn mako_parse_finish(
        parsed: *mut c_void,
        zone: *const c_char,
        offset: i32,
        output: *mut i64,
    ) -> i32;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseDiagnostic {
    pub warning: bool,
    pub code: i32,
    pub position: i32,
    pub character: u8,
    pub message: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseError {
    Diagnostics(Vec<ParseDiagnostic>),
    Incomplete,
    OffsetConflict,
    AbbreviationConflict(Vec<u8>),
    TimezoneConflict,
    DurationOverflow,
    AdditionOverflow {
        microseconds: i64,
        wrapped_total: i64,
    },
    InvalidZone,
    Allocation,
    InvalidInput,
    Internal,
}

struct Parsed(NonNull<c_void>);

impl Drop for Parsed {
    fn drop(&mut self) {
        // SAFETY: This is the sole owner of a result returned by create.
        // Its copied diagnostics contain no pointers into the C allocation.
        unsafe { mako_parse_free(self.0.as_ptr()) };
    }
}

impl Parsed {
    fn diagnostics(&self) -> Result<Vec<ParseDiagnostic>, ParseError> {
        let mut diagnostics = Vec::new();
        for warnings in [0, 1] {
            // SAFETY: The parse result stays alive for this entire method.
            let count = unsafe { mako_parse_error_count(self.0.as_ptr(), warnings) };
            if count < 0 {
                return Err(ParseError::Internal);
            }
            for index in 0..count {
                let (mut code, mut position, mut character) = (0, 0, 0);
                // SAFETY: The bridge checks the index; each output points to
                // live writable storage of the exact C type. The returned
                // terminated message is borrowed until this result is freed.
                let message = unsafe {
                    mako_parse_error(
                        self.0.as_ptr(),
                        warnings,
                        index,
                        &mut code,
                        &mut position,
                        &mut character,
                    )
                };
                if message.is_null() {
                    return Err(ParseError::Internal);
                }
                // SAFETY: The bridge returns a live terminated timelib message.
                let message = unsafe { CStr::from_ptr(message) }.to_bytes().to_vec();
                diagnostics.push(ParseDiagnostic {
                    warning: warnings != 0,
                    code,
                    position,
                    character,
                    message,
                });
            }
        }
        Ok(diagnostics)
    }
}

/// Parse explicit bytes. Format validation and BSON argument checks belong to
/// the caller. Embedded NULs in a format retain the C parser's termination rule.
pub fn from_string(
    input: &[u8],
    format: Option<&[u8]>,
    zone: &TimeZone,
) -> Result<i64, ParseError> {
    // The dependency records diagnostic positions as signed C integers.
    if input.len() > i32::MAX as usize || format.is_some_and(|f| f.len() > i32::MAX as usize) {
        return Err(ParseError::InvalidInput);
    }
    let format = format.map(|bytes| {
        let mut terminated = bytes.to_vec();
        terminated.push(0);
        terminated
    });
    let format_pointer = format
        .as_ref()
        .map_or(std::ptr::null(), |f| f.as_ptr().cast());
    // SAFETY: Input has the supplied length, and a non-null format is
    // terminated. Create copies what it needs and does not retain these slices.
    let pointer = unsafe { mako_parse_create(input.as_ptr().cast(), input.len(), format_pointer) };
    let parsed = Parsed(NonNull::new(pointer).ok_or(ParseError::Allocation)?);
    let diagnostics = parsed.diagnostics()?;
    if !diagnostics.is_empty() {
        return Err(ParseError::Diagnostics(diagnostics));
    }
    let (name, offset) = match &zone.0 {
        ZoneKind::Utc => (std::ptr::null(), 0),
        ZoneKind::Offset(seconds) => (std::ptr::null(), *seconds),
        ZoneKind::Named(name) => (name.as_ptr(), 0),
    };
    let mut output = 0;
    // SAFETY: This live result is finished once. The timezone name, when
    // present, is a validated CString; output is writable i64 storage.
    let status = unsafe { mako_parse_finish(parsed.0.as_ptr(), name, offset, &mut output) };
    match status {
        0 => Ok(output),
        1 => Err(ParseError::InvalidZone),
        2 => Err(ParseError::Allocation),
        3 => Err(ParseError::DurationOverflow),
        4 => Err(ParseError::InvalidInput),
        6 => Err(ParseError::Incomplete),
        7 => Err(ParseError::OffsetConflict),
        8 => {
            // SAFETY: An abbreviation belongs to the still-live parse result.
            let name = unsafe { mako_parse_abbreviation(parsed.0.as_ptr()) };
            let bytes = if name.is_null() {
                Vec::new()
            } else {
                // SAFETY: A non-null abbreviation is a terminated C string.
                unsafe { CStr::from_ptr(name) }.to_bytes().to_vec()
            };
            Err(ParseError::AbbreviationConflict(bytes))
        }
        9 => Err(ParseError::TimezoneConflict),
        10 => {
            // SAFETY: Finish leaves the normalized fraction in the live result.
            let microseconds = unsafe { mako_parse_microseconds(parsed.0.as_ptr()) };
            Err(ParseError::AdditionOverflow {
                microseconds,
                wrapped_total: output,
            })
        }
        _ => Err(ParseError::Internal),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(hex: &str) -> Vec<u8> {
        assert_eq!(hex.len() % 2, 0);
        hex.as_bytes()
            .chunks_exact(2)
            .map(|pair| {
                let text = std::str::from_utf8(pair).unwrap();
                u8::from_str_radix(text, 16).unwrap()
            })
            .collect()
    }

    #[test]
    fn strings_match_reference_dates_and_duration_failures() {
        for (index, line) in include_str!("../tests/fixtures/from_string.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let fields: Vec<_> = line.split('\t').collect();
            assert_eq!(fields.len(), 7);
            let input = bytes(fields[0]);
            let format = (fields[1] != "-").then(|| bytes(fields[1]));
            let zone = match fields[2] {
                "utc" => TimeZone::utc(),
                "offset" => TimeZone::offset(fields[3].parse().unwrap()),
                "named" => TimeZone::named(fields[3]).expect("captured timezone"),
                _ => panic!("unknown fixture timezone"),
            };
            let expected = match fields[4] {
                "date" => Ok(fields[5].parse::<i64>().unwrap()),
                "duration" => Err(ParseError::DurationOverflow),
                "addition" => Err(ParseError::AdditionOverflow {
                    microseconds: fields[5].parse().unwrap(),
                    wrapped_total: fields[6].parse().unwrap(),
                }),
                _ => panic!("unknown fixture outcome"),
            };
            assert_eq!(
                from_string(&input, format.as_deref(), &zone),
                expected,
                "fixture {index}: {line}"
            );
        }
    }

    #[test]
    fn diagnostics_own_bytes_after_the_parser_is_freed() {
        let failure = from_string(&[0xff], None, &TimeZone::utc()).unwrap_err();
        let ParseError::Diagnostics(diagnostics) = failure else {
            panic!("expected a byte diagnostic");
        };
        assert_eq!(diagnostics.len(), 1);
        let diagnostic = &diagnostics[0];
        assert!(!diagnostic.warning);
        assert_eq!(diagnostic.position, 0);
        assert_eq!(diagnostic.character, 0xff);
        assert_eq!(diagnostic.message, b"Unexpected character");
    }
    #[test]
    fn parser_stops_at_the_declared_input_length() {
        // The suffix is allocated and terminated, but is outside the slice
        // supplied to the public parser. It must never become trailing data.
        let guarded = b"2020-01-02%GUARD_AFTER_LENGTH\0";
        for format in [None, Some(b"%Y-%m-%d".as_slice())] {
            assert_eq!(
                from_string(&guarded[..10], format, &TimeZone::utc()),
                Ok(1_577_923_200_000),
            );
        }
    }
}
