//! Version 2 resume positions. A high-water mark sorts immediately before
//! any event at that timestamp. An event also identifies its position in a
//! transaction, invalidation, collection UUID and document or DDL operation.
use super::*;

use crate::key_string as key;

pub(super) struct Start {
    pub(super) at: Timestamp,
    pub(super) token: Document,
    pub(super) event: bool,
}

fn prefix(at: Timestamp) -> Vec<u8> {
    let mut data = Vec::with_capacity(96);
    data.push(0x82);
    data.extend(at.time.to_be_bytes());
    data.extend(at.increment.to_be_bytes());
    data.extend([0x2b, 4]);
    data
}

fn hex(bytes: &[u8]) -> String {
    const TABLE: &[u8] = b"0123456789ABCDEF";
    let mut s = String::with_capacity(2 * bytes.len());
    for b in bytes {
        s.push(TABLE[(b >> 4) as usize] as char);
        s.push(TABLE[(b & 15) as usize] as char);
    }
    s
}

const WATER: [u8; 5] = [0x29, 0x29, 0x6e, 0x14, 4];

pub(super) fn water(at: Timestamp) -> Document {
    let mut data = prefix(at);
    data.extend(WATER);
    doc! {"_data":hex(&data)}
}

pub(super) fn event(
    at: Timestamp,
    index: u32,
    invalid: bool,
    uuid: Option<&Bson>,
    identity: &Document,
    fragment: Option<u32>,
) -> Result<Document> {
    let mut bytes = prefix(at);
    bytes.extend([0x2c, 1, 0]);
    key::integer(&mut bytes, i64::from(index));
    bytes.push(if invalid { 0x6f } else { 0x6e });
    match uuid {
        Some(Bson::Binary(ui)) if ui.bytes.len() == 16 => {
            bytes.extend([0x5a, 16, 4]);
            bytes.extend(&ui.bytes);
        }
        _ => bytes.push(0x14),
    }
    let bits = key::identity(&mut bytes, identity)?;
    if let Some(n) = fragment {
        key::integer(&mut bytes, i64::from(n));
    }
    bytes.push(4);
    let mut token = doc! {"_data":hex(&bytes)};
    if let Some(bits) = bits {
        token.insert("_typeBits", bits);
    }
    Ok(token)
}

fn invalid_token() -> Error {
    Error::new(
        260,
        "InvalidResumeToken",
        "Invalid change stream resume token",
    )
}

impl Start {
    pub(super) fn parse(options: &Document, latest: Timestamp) -> Result<Self> {
        let resume = options.get_document("resumeAfter").ok();
        let start = options.get_document("startAfter").ok();
        let time = options.get_timestamp("startAtOperationTime").ok();
        if resume.is_some() && start.is_some() {
            return Err(Error::new(
                50865,
                "Location50865",
                "Do not specify both 'resumeAfter' and 'startAfter' in a $changeStream stage",
            ));
        }
        let Some(token) = resume.or(start) else {
            let at = time.unwrap_or_else(|| successor(latest));
            return Ok(Self {
                at,
                token: water(at),
                event: false,
            });
        };
        if time.is_some() {
            return Err(Error::new(
                40674,
                "Location40674",
                "Only one type of resume option is allowed, but multiple were found",
            ));
        }
        let data = token.get_str("_data").map_err(|_| invalid_token())?;
        if !data.len().is_multiple_of(2) || !data.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::new(
                9,
                "FailedToParse",
                "resume token string was not a valid hex string",
            ));
        }
        let raw: Vec<u8> = data
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| {
                let number = |b: u8| (b as char).to_digit(16).unwrap() as u8;
                number(pair[0]) * 16 + number(pair[1])
            })
            .collect();
        match raw.first().copied() {
            None | Some(4) => {
                return Err(Error::new(
                    40649,
                    "Location40649",
                    "invalid empty resume token",
                ))
            }
            Some(0xaa) => {
                return Err(Error::new(
                    50816,
                    "Location50816",
                    "KeyString format error: Failed to find null terminator in string.",
                ))
            }
            Some(0x82) if raw.len() >= 9 => (),
            Some(1 | 0x82) => {
                return Err(Error::new(
                    15,
                    "Overflow",
                    "Invalid advance past end of resume token",
                ))
            }
            Some(k) => {
                return Err(Error::new(
                    50811,
                    "Location50811",
                    format!("KeyString format error: Unknown type: {k}"),
                ))
            }
        }
        let at = Timestamp {
            time: u32::from_be_bytes(raw[1..5].try_into().unwrap()),
            increment: u32::from_be_bytes(raw[5..9].try_into().unwrap()),
        };
        if raw.get(9..11) != Some(&[0x2b, 4]) {
            return Err(Error::new(
                50796,
                "Location50796",
                "Resume Token does not contain version",
            ));
        }
        if raw[11..] == WATER {
            return Ok(Self {
                at,
                token: water(at),
                event: false,
            });
        }
        if !raw[11..].starts_with(&[0x2c, 1, 0]) {
            return Err(invalid_token());
        }
        let len = match raw.get(14) {
            Some(0x29) => 0,
            Some(n @ 0x2b..=0x2e) => usize::from(n - 0x2a),
            _ => return Err(invalid_token()),
        };
        match raw.get(15+len) {
            Some(0x6f) if resume.is_some()=>return Err(Error::new(260,"InvalidResumeToken","Attempting to resume a change stream using 'resumeAfter' is not allowed from an invalidate notification")),
            Some(0x6e|0x6f)=>(),
            _=>return Err(invalid_token()),
        }
        match raw.get(16 + len..) {
            Some([0x14, 0x46, ..]) => (),
            Some([0x5a, 16, 4, rest @ ..]) if rest.get(16) == Some(&0x46) => (),
            _ => {
                return Err(Error::new(
                    207,
                    "InvalidUUID",
                    "uuid must be a 16-byte binary field with UUID (4) subtype",
                ))
            }
        }
        let mut normalized = data.to_ascii_uppercase();
        if !normalized.ends_with("04") {
            normalized.push_str("04");
        }
        let mut out = doc! {"_data":normalized};
        if let Some(bits) = token.get("_typeBits") {
            out.insert("_typeBits", bits.clone());
        }
        Ok(Self {
            at,
            token: out,
            event: true,
        })
    }
}

// A fragment ordinal is a nonnegative KeyString integer after the event
// identifier and immediately before the end marker.
pub(super) fn fragment(token: &Document, index: u32) -> Result<Document> {
    let mut token = token.clone();
    let text = token
        .get_str("_data")
        .map_err(|_| malformed())?
        .strip_suffix("04")
        .ok_or_else(malformed)?;
    let mut end = Vec::new();
    key::integer(&mut end, i64::from(index));
    end.push(4);
    token.insert("_data", format!("{}{}", text, hex(&end)));
    Ok(token)
}

pub(super) fn parent(token: &Document) -> Option<String> {
    let text = token.get_str("_data").ok()?.strip_suffix("04")?;
    for width in 0..=4 {
        let offset = text.len().checked_sub(2 + width * 2)?;
        let prefix = text.get(..offset)?;
        if !prefix.ends_with("0000") {
            continue;
        }
        let byte = u8::from_str_radix(text.get(offset..offset + 2)?, 16).ok()?;
        if (width == 0 && byte == 0x29)
            || (width > 0
                && byte == 0x2a + width as u8
                && !text[offset + 2..].starts_with("00")
                && u32::from_str_radix(&text[offset + 2..], 16)
                    .ok()?
                    .is_multiple_of(2))
        {
            return Some(format!("{prefix}04"));
        }
    }
    None
}
