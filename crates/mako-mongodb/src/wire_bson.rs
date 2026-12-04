//! Structural BSON validation before decoding into owned values. Every cursor
//! movement is bounded by the actual outer document, never a nested length.
use crate::error::{Error, Result};

const MAX_DEPTH: usize = 200;

#[derive(Clone, Copy)]
struct Frame<'a> {
    end: usize,
    name: &'a [u8],
    scope: bool,
}

struct Validator<'a> {
    input: &'a [u8],
    position: usize,
    end: usize,
    frames: [Frame<'a>; MAX_DEPTH + 1],
    depth: usize,
    name: Option<&'a [u8]>,
    identifier: Option<&'a [u8]>,
}

pub(crate) fn validate(input: &[u8]) -> Result<usize> {
    let mut validator = Validator {
        input,
        position: 0,
        end: input.len(),
        frames: [Frame {
            end: 0,
            name: b"",
            scope: false,
        }; MAX_DEPTH + 1],
        depth: 0,
        name: None,
        identifier: None,
    };
    validator.document()
}

impl<'a> Validator<'a> {
    fn error(&self, message: impl AsRef<[u8]>) -> Error {
        self.failure(22, "InvalidBSON", message.as_ref())
    }

    fn failure(&self, code: i32, name: &'static str, message: &[u8]) -> Error {
        let mut context = b"in element with field name '".to_vec();
        for frame in &self.frames[1..=self.depth.min(MAX_DEPTH)] {
            context.extend_from_slice(frame.name);
            context.push(b'.');
        }
        context.extend_from_slice(self.name.unwrap_or(b"?"));
        context.extend_from_slice(b"' in object with ");
        let identifier = self.identifier.and_then(|element| {
            let mut bytes = ((element.len() + 5) as i32).to_le_bytes().to_vec();
            bytes.extend_from_slice(element);
            bytes.push(0);
            let document = crate::codec::decode(&bytes).ok()?;
            let value = document.get("_id")?;
            let mut text = b"_id: ".to_vec();
            crate::bson_diagnostic::value(&mut text, value).ok()?;
            Some(text)
        });
        context.extend_from_slice(identifier.as_deref().unwrap_or(b"unknown _id"));
        let mut bytes = message.to_vec();
        bytes.push(b' ');
        escape(&mut bytes, &context);
        Error::from_bytes(code, name, bytes)
    }

    fn advance(&mut self, count: usize) -> Result<()> {
        let end = self
            .position
            .checked_add(count)
            .filter(|end| *end < self.end)
            .ok_or_else(|| self.error("BSON size is larger than buffer size"))?;
        self.position = end;
        Ok(())
    }

    fn integer(&mut self) -> Result<i32> {
        let start = self.position;
        self.advance(4)?;
        Ok(i32::from_le_bytes(
            self.input[start..self.position].try_into().unwrap(),
        ))
    }

    fn string(&mut self) -> Result<()> {
        let size = self.integer()? as u32 as usize;
        self.advance(size)?;
        if size == 0 || self.input[self.position - 1] != 0 {
            return Err(self.error("Not null terminated string"));
        }
        Ok(())
    }

    fn cstring(&mut self) -> Result<&'a [u8]> {
        let start = self.position;
        let size = self
            .input
            .get(start..self.end)
            .and_then(|bytes| bytes.iter().position(|byte| *byte == 0))
            .ok_or_else(|| self.error("BSON size is larger than buffer size"))?;
        self.position += size + 1;
        Ok(&self.input[start..start + size])
    }

    fn push(&mut self, name: &'a [u8], scope: bool) -> Result<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.failure(
                15,
                "Overflow",
                b"BSONObj exceeds maximum nested object depth",
            ));
        }
        let start = self.position;
        let size = self.integer()?;
        if size < 5 {
            return Err(self.error(format!(
                "Nested BSON object has to be at least 5 bytes (decoded length: {size})"
            )));
        }
        // Encoded ends are compared with the actual cursor at EOO. They never
        // control a slice, read, allocation or the outer buffer bound.
        self.frames[self.depth] = Frame {
            end: start + size as usize,
            name,
            scope,
        };
        Ok(())
    }

    fn document(&mut self) -> Result<usize> {
        if self.input.len() < 5 {
            return Err(self.error("BSON data has to be at least 5 bytes"));
        }
        let size = self.integer()?;
        if size < 5 {
            return Err(self.error("BSON data has to be at least 5 bytes"));
        }
        let size = size as usize;
        if size > self.input.len() {
            return Err(self.error(format!(
                "Incorrect BSON length {size} should be less or equal to {}",
                self.input.len()
            )));
        }
        self.end = size;
        self.frames[0].end = size;
        if self.input[size - 1] != 0 {
            return Err(self.error("BSON object not terminated with EOO"));
        }
        loop {
            if self.position >= self.end {
                return Err(self.error("BSON size is larger than buffer size"));
            }
            let start = self.position;
            let kind = self.input[start];
            self.position += 1;
            if kind == 0 {
                if self.position != self.frames[self.depth].end {
                    return Err(self.error("incorrect BSON length"));
                }
                if self.depth != 0 && self.frames[self.depth - 1].scope {
                    self.depth -= 1;
                    if self.position != self.frames[self.depth].end {
                        return Err(self.error("incorrect BSON length"));
                    }
                }
                if self.depth == 0 {
                    return Ok(size);
                }
                self.depth -= 1;
                continue;
            }
            let name = self.cstring()?;
            self.name = Some(name);
            match kind {
                1 | 9 | 17 | 18 => self.advance(8)?,
                2 | 13 | 14 => self.string()?,
                3 | 4 => self.push(name, false)?,
                5 => {
                    let size = self.integer()? as u32 as usize;
                    self.advance(1)?;
                    self.advance(size)?;
                }
                6 | 10 | 127 | 255 => self.advance(0)?,
                7 => self.advance(12)?,
                8 => {
                    let start = self.position;
                    self.advance(1)?;
                    if self.input[start] > 1 {
                        return Err(self.error("BSON bool is neither false nor true"));
                    }
                }
                11 => {
                    self.advance(0)?;
                    self.cstring()?;
                    self.advance(0)?;
                    self.cstring()?;
                    self.advance(0)?;
                }
                12 => {
                    self.string()?;
                    self.advance(12)?;
                }
                15 => {
                    self.push(name, true)?;
                    self.string()?;
                    let tail = &self.input[self.position..self.end];
                    self.name = Some(
                        &tail[..tail
                            .iter()
                            .position(|byte| *byte == 0)
                            .unwrap_or(tail.len())],
                    );
                    self.push(b"", false)?;
                }
                16 => self.advance(4)?,
                19 => self.advance(16)?,
                _ => return Err(self.error(format!("Unrecognized BSON type {kind}"))),
            }
            if self.depth == 0 && name == b"_id" {
                self.identifier = Some(&self.input[start..self.position]);
            }
        }
    }
}

fn escape(output: &mut Vec<u8>, input: &[u8]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for byte in input {
        match byte {
            b'"' => output.extend_from_slice(b"\\\""),
            b'\\' => output.extend_from_slice(b"\\\\"),
            8 => output.extend_from_slice(b"\\b"),
            12 => output.extend_from_slice(b"\\f"),
            b'\n' => output.extend_from_slice(b"\\n"),
            b'\r' => output.extend_from_slice(b"\\r"),
            b'\t' => output.extend_from_slice(b"\\t"),
            0..=31 => {
                output.extend_from_slice(b"\\u00");
                output.push(HEX[(*byte >> 4) as usize]);
                output.push(HEX[(*byte & 15) as usize]);
            }
            byte => output.push(*byte),
        }
    }
}

pub(crate) fn oversized(size: usize, maximum: usize, first: Option<(&[u8], &bson::Bson)>) -> Error {
    let mut message = format!(
        "BSONObj size: {size} (0x{size:X}) is invalid. Size must be between 0 and {maximum}({}MB)",
        maximum / (1024 * 1024)
    )
    .into_bytes();
    if let Some((name, value)) = first {
        message.extend_from_slice(b" First element: ");
        message.extend_from_slice(name);
        message.extend_from_slice(b": ");
        let _ = crate::bson_diagnostic::value(&mut message, value);
    }
    Error::from_bytes(10334, "BSONObjectTooLarge", message)
}

pub(crate) fn oversized_shared(
    size: usize,
    maximum: usize,
    first: Option<(&[u8], &crate::expression_value::Value)>,
) -> Error {
    let mut message = format!(
        "BSONObj size: {size} (0x{size:X}) is invalid. Size must be between 0 and {maximum}({}MB)",
        maximum / (1024 * 1024)
    )
    .into_bytes();
    if let Some((name, value)) = first {
        message.extend_from_slice(b" First element: ");
        message.extend_from_slice(name);
        message.extend_from_slice(b": ");
        let _ = crate::bson_diagnostic::shared_element(&mut message, value);
    }
    Error::from_bytes(10334, "BSONObjectTooLarge", message)
}

pub(crate) fn oversized_bytes(bytes: &[u8], maximum: usize) -> Error {
    let first = (|| {
        let raw = bson::RawDocument::from_bytes(bytes).ok()?;
        let element = raw.iter_elements().next()?.ok()?;
        let length = 2 + element.key_bytes().len() + element.len();
        let mut encoded = ((length + 5) as i32).to_le_bytes().to_vec();
        encoded.extend_from_slice(bytes.get(4..4 + length)?);
        encoded.push(0);
        crate::codec::decode(&encoded).ok()
    })();
    oversized(
        bytes.len(),
        maximum,
        first.as_ref().and_then(|doc| {
            doc.iter()
                .next()
                .map(|(key, value)| (key.as_bytes(), value))
        }),
    )
}
