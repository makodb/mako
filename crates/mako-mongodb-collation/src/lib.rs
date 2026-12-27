//! Immutable collators backed by ICU 57.1, the version used by MongoDB 8.0.
//! This is the only crate that crosses the ICU ABI. No ICU object can be
//! modified once a caller receives it, including during cursor continuation.
use std::cmp::Ordering;
use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr::NonNull;

// These are stable enum values from unicode/ucol.h and unicode/uloc.h.
// Bind the versioned symbols so a different ICU cannot silently change the
// ordering of persistent keys.
const FRENCH_COLLATION: i32 = 0;
const ALTERNATE_HANDLING: i32 = 1;
const CASE_FIRST: i32 = 2;
const CASE_LEVEL: i32 = 3;
const NORMALIZATION_MODE: i32 = 4;
const STRENGTH: i32 = 5;
const NUMERIC_COLLATION: i32 = 7;
const IDENTICAL: i32 = 15;
const OFF: i32 = 16;
const ON: i32 = 17;
const SHIFTED: i32 = 20;
const NON_IGNORABLE: i32 = 21;
const LOWER_FIRST: i32 = 24;
const UPPER_FIRST: i32 = 25;
const SPACE: i32 = 0x1000;
const PUNCTUATION: i32 = 0x1001;
const VALID_LOCALE: i32 = 1;

unsafe extern "C" {
    fn ucol_open_57(locale: *const c_char, status: *mut i32) -> *mut c_void;
    fn ucol_close_57(collator: *mut c_void);
    fn ucol_getLocaleByType_57(
        collator: *const c_void,
        kind: i32,
        status: *mut i32,
    ) -> *const c_char;
    fn ucol_setAttribute_57(collator: *mut c_void, attr: i32, value: i32, status: *mut i32);
    fn ucol_getAttribute_57(collator: *const c_void, attr: i32, status: *mut i32) -> i32;
    fn ucol_setMaxVariable_57(collator: *mut c_void, category: i32, status: *mut i32);
    fn ucol_strcollUTF8_57(
        collator: *const c_void,
        left: *const c_char,
        left_len: i32,
        right: *const c_char,
        right_len: i32,
        status: *mut i32,
    ) -> i32;
    fn ucol_getSortKey_57(
        collator: *const c_void,
        source: *const u16,
        length: i32,
        dest: *mut u8,
        capacity: i32,
    ) -> i32;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaseFirst {
    #[default]
    Off,
    Lower,
    Upper,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub strength: u8,
    pub case_level: bool,
    pub case_first: Option<CaseFirst>,
    pub numeric: bool,
    pub shifted: Option<bool>,
    pub space_only: bool,
    pub normalization: Option<bool>,
    pub backwards: Option<bool>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            strength: 3,
            case_level: false,
            case_first: None,
            numeric: false,
            shifted: None,
            space_only: false,
            normalization: None,
            backwards: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Locale,
    Strength,
    Length,
    Icu(i32),
    InvalidKey,
}

fn check(status: i32) -> Result<(), Error> {
    // Negative statuses denote warnings, e.g. normal locale fallback.
    if status > 0 {
        Err(Error::Icu(status))
    } else {
        Ok(())
    }
}

#[derive(Debug)]
pub struct Collator(NonNull<c_void>);

// SAFETY: The handle owns one service object, with no thread-local resources.
// No other code can access the handle when ownership is moved.
unsafe impl Send for Collator {}
// SAFETY: ICU documents concurrent const operations on a service as thread
// safe. Only construction, before sharing, calls the mutable APIs.
unsafe impl Sync for Collator {}

impl Drop for Collator {
    fn drop(&mut self) {
        // SAFETY: The handle is live, owned and closed exactly once.
        unsafe { ucol_close_57(self.0.as_ptr()) }
    }
}

impl Collator {
    pub fn open(locale: &str, options: Options) -> Result<Self, Error> {
        // Only locale identifiers reach ICU, never user-defined rule strings.
        if locale.is_empty() || locale.len() >= 256 || !locale.is_ascii() {
            return Err(Error::Locale);
        }
        let locale = CString::new(locale).map_err(|_| Error::Locale)?;
        let strength = match options.strength {
            1..=4 => i32::from(options.strength) - 1,
            5 => IDENTICAL,
            _ => return Err(Error::Strength),
        };
        let mut status = 0;
        // SAFETY: locale is terminated and lives through the call. ICU returns
        // an owned service object or a null pointer on failure.
        let raw = unsafe { ucol_open_57(locale.as_ptr(), &mut status) };
        let this = Self(NonNull::new(raw).ok_or(Error::Icu(status))?);
        check(status)?;
        let flag = |value| if value { ON } else { OFF };
        let case_first = options.case_first.map(|value| match value {
            CaseFirst::Off => OFF,
            CaseFirst::Lower => LOWER_FIRST,
            CaseFirst::Upper => UPPER_FIRST,
        });
        status = 0;
        for (attr, value) in [
            (STRENGTH, strength),
            (CASE_LEVEL, flag(options.case_level)),
            (NUMERIC_COLLATION, flag(options.numeric)),
        ]
        .into_iter()
        .chain(case_first.map(|v| (CASE_FIRST, v)))
        .chain(options.normalization.map(|v| (NORMALIZATION_MODE, flag(v))))
        .chain(
            options
                .shifted
                .map(|v| (ALTERNATE_HANDLING, if v { SHIFTED } else { NON_IGNORABLE })),
        )
        .chain(options.backwards.map(|v| (FRENCH_COLLATION, flag(v))))
        {
            // SAFETY: We exclusively own raw. Both enum values are from the
            // ICU attribute table and the status pointer is writable.
            unsafe { ucol_setAttribute_57(raw, attr, value, &mut status) };
            check(status)?;
        }
        let category = if options.space_only {
            SPACE
        } else {
            PUNCTUATION
        };
        // SAFETY: The collator is still uniquely owned and the category is
        // a supported UColReorderCode.
        unsafe { ucol_setMaxVariable_57(raw, category, &mut status) };
        check(status)?;
        Ok(this)
    }

    pub fn valid_locale(&self) -> Result<&str, Error> {
        let mut status = 0;
        // SAFETY: ICU keeps the returned NUL-terminated string alive for
        // the life of the immutable collator. Check failures before reading.
        let raw = unsafe { ucol_getLocaleByType_57(self.0.as_ptr(), VALID_LOCALE, &mut status) };
        check(status)?;
        if raw.is_null() {
            return Err(Error::Locale);
        }
        // SAFETY: The return lifetime is tied to self, as required by ICU.
        unsafe { CStr::from_ptr(raw) }
            .to_str()
            .map_err(|_| Error::Locale)
    }

    fn attribute(&self, attr: i32) -> Result<i32, Error> {
        let mut status = 0;
        // SAFETY: Const operation over a live handle and valid status pointer.
        let value = unsafe { ucol_getAttribute_57(self.0.as_ptr(), attr, &mut status) };
        check(status)?;
        Ok(value)
    }

    pub fn backwards(&self) -> Result<bool, Error> {
        Ok(self.attribute(FRENCH_COLLATION)? == ON)
    }

    pub fn normalization(&self) -> Result<bool, Error> {
        Ok(self.attribute(NORMALIZATION_MODE)? == ON)
    }

    pub fn shifted(&self) -> Result<bool, Error> {
        Ok(self.attribute(ALTERNATE_HANDLING)? == SHIFTED)
    }

    pub fn case_first(&self) -> Result<CaseFirst, Error> {
        Ok(match self.attribute(CASE_FIRST)? {
            LOWER_FIRST => CaseFirst::Lower,
            UPPER_FIRST => CaseFirst::Upper,
            _ => CaseFirst::Off,
        })
    }

    pub fn compare(&self, left: &[u8], right: &[u8]) -> Result<Ordering, Error> {
        let left_len = i32::try_from(left.len()).map_err(|_| Error::Length)?;
        let right_len = i32::try_from(right.len()).map_err(|_| Error::Length)?;
        let mut status = 0;
        // SAFETY: Explicit, nonnegative byte lengths preserve embedded NULs
        // and bound both reads. Invalid UTF-8 uses ICU replacement semantics.
        let order = unsafe {
            ucol_strcollUTF8_57(
                self.0.as_ptr(),
                left.as_ptr().cast(),
                left_len,
                right.as_ptr().cast(),
                right_len,
                &mut status,
            )
        };
        check(status)?;
        Ok(order.cmp(&0))
    }

    pub fn sort_key(&self, text: &str) -> Result<Vec<u8>, Error> {
        let mut source: Vec<_> = text.encode_utf16().collect();
        let length = i32::try_from(source.len()).map_err(|_| Error::Length)?;
        source.push(0);
        let mut result = vec![0u8; 64];
        loop {
            let capacity = i32::try_from(result.len()).map_err(|_| Error::Length)?;
            // SAFETY: source contains length UTF-16 units and a terminator.
            // result provides capacity writable bytes. ICU reports the full
            // required size including the final zero, even after truncation.
            let required = unsafe {
                ucol_getSortKey_57(
                    self.0.as_ptr(),
                    source.as_ptr(),
                    length,
                    result.as_mut_ptr(),
                    capacity,
                )
            };
            if required <= 0 {
                return Err(Error::InvalidKey);
            }
            if required > capacity {
                result.resize(required as usize, 0);
                continue;
            }
            result.truncate(required as usize);
            if result.pop() != Some(0) {
                return Err(Error::InvalidKey);
            }
            return Ok(result);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_comparisons_agree() {
        let options = Options {
            numeric: true,
            strength: 2,
            ..Options::default()
        };
        let c = Collator::open("en", options).unwrap();
        assert_eq!(c.valid_locale().unwrap(), "en");
        let long = "Öro東京".repeat(70);
        let words = [
            "",
            "a\0b",
            "Ab",
            "ab",
            "áb",
            "a\u{301}b",
            "a2",
            "a10",
            "ä",
            "🫐",
            &long,
        ];
        assert!(c.sort_key(&long).unwrap().len() > 64);
        for x in words {
            for y in words {
                assert_eq!(
                    c.compare(x.as_bytes(), y.as_bytes()).unwrap(),
                    c.sort_key(x).unwrap().cmp(&c.sort_key(y).unwrap())
                );
            }
        }
        assert_eq!(c.compare(b"a10", b"a2"), Ok(Ordering::Greater));
        assert_eq!(c.compare(b"Ab", b"ab"), Ok(Ordering::Equal));
    }

    #[test]
    fn validates_identifiers_and_reports_locale_fallback() {
        assert!(matches!(
            Collator::open("fr\0CA", Options::default()),
            Err(Error::Locale)
        ));
        let c = Collator::open("fr_CA", Options::default()).unwrap();
        assert!(c.backwards().unwrap());
        let c = Collator::open("en_GB", Options::default()).unwrap();
        assert_eq!(c.valid_locale().unwrap(), "en");
    }
}
