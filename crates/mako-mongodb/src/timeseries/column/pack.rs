//! Simple-8b packing for the integer streams in BSON Column subtype 7.
//! The low nibble selects a layout. All ones in a slot means missing,
//! which is different from repeating a value or encoding a BSON null.
use super::{invalid, Result};

pub(super) const LIMIT: u64 = (1_u64 << 60) - 1;
const WIDTHS: [u8; 14] = [1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 15, 20, 30, 60];

fn word(input: &[Option<u64>]) -> (u64, usize) {
    for (i, width) in WIDTHS.into_iter().enumerate() {
        let count = 60 / usize::from(width);
        if count > input.len() {
            continue;
        }
        let mask = (1_u64 << width) - 1;
        if input[..count].iter().flatten().any(|n| *n >= mask) {
            continue;
        }
        let selector = (i + 1) as u64;
        let start = if matches!(selector, 7 | 8) { 8 } else { 4 };
        let mut result = selector;
        for (position, value) in input[..count].iter().enumerate() {
            result |= value.unwrap_or(mask) << (start + position * usize::from(width));
        }
        return (result, count);
    }
    unreachable!("larger values must be stored as literals")
}

pub(super) fn write(mut input: &[Option<u64>], scale: u8, output: &mut Vec<u8>) {
    // A literal initializes the delta stream to zero. It can be followed
    // immediately by an RLE word. A leading skip still needs a packed word.
    let mut previous = Some(0);
    while !input.is_empty() {
        let header = output.len();
        output.push(scale);
        for n in 0..16 {
            output[header] = scale | n;
            let repeated = if input.len() >= 120 && previous == input[0] {
                input
                    .iter()
                    .take(1920)
                    .take_while(|v| **v == input[0])
                    .count()
                    / 120
            } else {
                0
            };
            let (block, consumed) = if repeated > 0 {
                (((repeated - 1) as u64) << 4 | 15, 120 * repeated)
            } else {
                word(input)
            };
            output.extend_from_slice(&block.to_le_bytes());
            previous = input[consumed - 1];
            input = &input[consumed..];
            if input.is_empty() {
                break;
            }
        }
    }
}

/// Selectors 7 and 8 dedicate the spare nibble to an extension. Extended
/// slots store significant bits and a count of trailing bits or nibbles.
fn layout(selector: u8, extension: u8) -> Result<(u8, u8, u8)> {
    let index = usize::from(extension);
    Ok(match (selector, extension) {
        (7, 1..=9) => ([0, 6, 7, 8, 9, 11, 14, 18, 28, 56][index], 4, 1),
        (8, 1..=7) => ([0, 8, 9, 11, 14, 18, 28, 56][index], 4, 4),
        (8, 8..=13) => ([9, 11, 14, 18, 28, 56][index - 8], 5, 4),
        (7 | 8, 1..) | (0 | 15, _) => return Err(invalid()),
        _ => (WIDTHS[usize::from(selector) - 1], 0, 1),
    })
}

#[derive(Default)]
pub(super) struct Decoder {
    last: Option<u128>,
    slots: u64,
    mask: u64,
    width: u8,
    zeros: u8,
    unit: u8,
    left: usize,
}

impl Decoder {
    pub(super) fn after_literal() -> Self {
        Self {
            last: Some(0),
            ..Self::default()
        }
    }

    pub(super) fn load(&mut self, block: u64) -> Result<()> {
        let selector = (block & 15) as u8;
        let ext = ((block >> 4) & 15) as u8;
        if selector == 15 {
            self.left = (usize::from(ext) + 1) * 120;
            self.width = 0;
            return Ok(());
        }
        (self.width, self.zeros, self.unit) = layout(selector, ext)?;
        let start = if matches!(selector, 7 | 8) { 8 } else { 4 };
        self.mask = (1_u64 << self.width) - 1;
        self.slots = block >> start;
        self.left = (64 - start) / usize::from(self.width);
        Ok(())
    }

    pub(super) fn pending(&self) -> bool {
        self.left != 0
    }

    pub(super) fn pop(&mut self) -> Option<u128> {
        debug_assert!(self.pending());
        self.left -= 1;
        if self.width != 0 {
            let slot = self.slots & self.mask;
            self.slots >>= self.width;
            self.last = if slot == self.mask {
                None
            } else {
                let shift = ((slot & ((1 << self.zeros) - 1)) as u8) * self.unit;
                let value = u128::from(slot >> self.zeros);
                Some(value << shift)
            };
        }
        self.last
    }
}
