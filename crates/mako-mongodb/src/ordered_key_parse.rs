//! Find component boundaries without decoding BSON values or copying long keys.
use crate::error::{Error, Result};

pub(crate) fn component_len(key: &[u8], descending: bool) -> Result<usize> {
    let mut reader = Reader {
        key,
        position: 0,
        mask: if descending { 255 } else { 0 },
        decode_depth: false,
    };
    let tag = reader.byte()?;
    reader.payload(tag, 0)?;
    Ok(reader.position)
}

/// BSON decoding of an index key adds its result document's enclosing level.
/// Encoding and byte comparisons can still use a key at this boundary.
pub(crate) fn validate_decoded_depth(key: &[u8], descending: bool) -> Result<()> {
    // Scalar keys cannot exhaust a nesting budget. In particular, avoid
    // walking a multi-megabyte string when a scan only needs its depth.
    let mask = if descending { 255 } else { 0 };
    if !matches!(key.first().map(|tag| tag ^ mask), Some(22 | 27 | 67)) {
        return Ok(());
    }
    checked_component_len(key, descending).map(|_| ())
}

pub(crate) fn checked_component_len(key: &[u8], descending: bool) -> Result<usize> {
    let mut reader = Reader {
        key,
        position: 0,
        mask: if descending { 255 } else { 0 },
        decode_depth: true,
    };
    let tag = reader.byte()?;
    reader.payload(tag, 1)?;
    Ok(reader.position)
}

fn invalid() -> Error {
    Error::new(1, "InternalError", "invalid ordered index component")
}

struct Reader<'a> {
    key: &'a [u8],
    position: usize,
    mask: u8,
    decode_depth: bool,
}

impl Reader<'_> {
    fn byte(&mut self) -> Result<u8> {
        let byte = self.key.get(self.position).ok_or_else(invalid)? ^ self.mask;
        self.position += 1;
        Ok(byte)
    }

    fn skip(&mut self, count: usize) -> Result<()> {
        self.position = self
            .position
            .checked_add(count)
            .filter(|end| *end <= self.key.len())
            .ok_or_else(invalid)?;
        Ok(())
    }

    fn length(&mut self) -> Result<usize> {
        Ok(u32::from_be_bytes([self.byte()?, self.byte()?, self.byte()?, self.byte()?]) as usize)
    }

    fn string(&mut self) -> Result<()> {
        loop {
            if self.byte()? == 0 {
                match self.byte()? {
                    0 => return Ok(()),
                    255 => (),
                    _ => return Err(invalid()),
                }
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<()> {
        loop {
            let tag = self.byte()?;
            if tag == 0 {
                return Ok(());
            }
            self.string()?;
            self.payload(tag, depth + 1)?;
        }
    }

    fn payload(&mut self, tag: u8, depth: usize) -> Result<()> {
        if depth > 200 {
            return Err(if self.decode_depth {
                Error::new(
                    15,
                    "Overflow",
                    "index key exceeds maximum BSON nesting depth",
                )
            } else {
                invalid()
            });
        }
        match tag {
            1 | 2 | 7 | 129 => Ok(()),
            12 => match self.byte()? {
                0 | 1 | 3 | 5 => Ok(()),
                category @ (2 | 4) => {
                    self.skip(4)?;
                    loop {
                        let digit = self.byte()? ^ if category == 2 { 255 } else { 0 };
                        if digit == 0 {
                            return Ok(());
                        }
                        if !digit.is_ascii_digit() {
                            return Err(invalid());
                        }
                    }
                }
                _ => Err(invalid()),
            },
            17 | 62 => self.string(),
            22 => self.object(depth),
            27 => loop {
                let tag = self.byte()?;
                if tag == 0 {
                    return Ok(());
                }
                self.payload(tag, depth + 1)?;
            },
            32 => {
                let length = self.length()?;
                let subtype = self.byte()?;
                self.skip(if subtype == 2 {
                    length.checked_sub(4).ok_or_else(invalid)?
                } else {
                    length
                })
            }
            37 => self.skip(12),
            42 => {
                if self.byte()? <= 1 {
                    Ok(())
                } else {
                    Err(invalid())
                }
            }
            47 | 49 => self.skip(8),
            52 => {
                self.string()?;
                self.string()
            }
            57 => {
                let length = self.length()?;
                self.skip(length.checked_add(12).ok_or_else(invalid)?)
            }
            67 => {
                self.string()?;
                self.object(depth + usize::from(self.decode_depth))
            }
            _ => Err(invalid()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_components_do_not_consume_record_suffixes() {
        for bytes in [
            vec![],
            vec![0],
            vec![17, 0],
            vec![17, 0, 1],
            vec![12, 8],
            vec![12, 4, 0, 0, 0, 0, b'x', 0],
            vec![42, 2],
            vec![32, 0, 0, 0, 1, 2],
            vec![57, 255, 255, 255, 255],
            vec![22, 17, 0, 0],
            vec![27, 17, 0],
        ] {
            assert!(component_len(&bytes, false).is_err(), "{bytes:?}");
            let descending: Vec<_> = bytes.iter().map(|byte| !byte).collect();
            assert!(component_len(&descending, true).is_err(), "{bytes:?}");
        }
    }
}
