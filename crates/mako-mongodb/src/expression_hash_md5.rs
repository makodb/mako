//! Streaming MD5 for MongoDB hashed keys, GridFS and database checksums.
//! Use this digest only for format compatibility.
pub(crate) struct Md5 {
    state: [u32; 4],
    length: u64,
    pending: [u8; 64],
    used: usize,
}

impl Md5 {
    pub(crate) fn new() -> Self {
        Self {
            state: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476],
            length: 0,
            pending: [0; 64],
            used: 0,
        }
    }

    pub(crate) fn update(&mut self, mut bytes: &[u8]) {
        self.length = self.length.wrapping_add(bytes.len() as u64);
        if self.used != 0 {
            let take = (64 - self.used).min(bytes.len());
            self.pending[self.used..self.used + take].copy_from_slice(&bytes[..take]);
            self.used += take;
            bytes = &bytes[take..];
            if self.used < 64 {
                return;
            }
            compress(&mut self.state, &self.pending);
            self.used = 0;
        }
        while bytes.len() >= 64 {
            compress(&mut self.state, bytes[..64].try_into().unwrap());
            bytes = &bytes[64..];
        }
        self.pending[..bytes.len()].copy_from_slice(bytes);
        self.used = bytes.len();
    }

    pub(crate) fn hex(self) -> String {
        self.finish()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    pub(crate) fn finish(mut self) -> [u8; 16] {
        let bits = self.length.wrapping_mul(8).to_le_bytes();
        self.update(&[0x80]);
        let padding = if self.used <= 56 {
            56 - self.used
        } else {
            120 - self.used
        };
        self.update(&[0; 64][..padding]);
        self.update(&bits);
        debug_assert_eq!(self.used, 0);
        let mut digest = [0; 16];
        for (bytes, word) in digest.chunks_exact_mut(4).zip(self.state) {
            bytes.copy_from_slice(&word.to_le_bytes());
        }
        digest
    }
}

fn compress(state: &mut [u32; 4], block: &[u8; 64]) {
    const SHIFT: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const TABLE: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let words: [u32; 16] = std::array::from_fn(|index| {
        u32::from_le_bytes(block[index * 4..index * 4 + 4].try_into().unwrap())
    });
    let [mut a, mut b, mut c, mut d] = *state;
    for index in 0..64 {
        let (mix, position) = match index {
            0..=15 => ((b & c) | (!b & d), index),
            16..=31 => ((d & b) | (!d & c), (5 * index + 1) % 16),
            32..=47 => (b ^ c ^ d, (3 * index + 5) % 16),
            _ => (c ^ (b | !d), (7 * index) % 16),
        };
        let next = b.wrapping_add(
            a.wrapping_add(mix)
                .wrapping_add(TABLE[index])
                .wrapping_add(words[position])
                .rotate_left(SHIFT[index]),
        );
        [a, b, c, d] = [d, next, b, c];
    }
    for (slot, value) in state.iter_mut().zip([a, b, c, d]) {
        *slot = slot.wrapping_add(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bytes(text: &str) -> Vec<u8> {
        text.as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }
    #[test]
    fn standard_digest_vectors_and_incremental_boundaries() {
        for (input, expected) in [
            ("", "d41d8cd98f00b204e9800998ecf8427e"),
            ("a", "0cc175b9c0f1b6a831c399e269772661"),
            ("abc", "900150983cd24fb0d6963f7d28e17f72"),
            ("message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
            (
                "abcdefghijklmnopqrstuvwxyz",
                "c3fcd3d76192e4007dfb496cca67e13b",
            ),
            (
                "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
                "d174ab98d277d9f5a5611c2c9f419d9f",
            ),
            (
                "12345678901234567890123456789012345678901234567890123456789012345678901234567890",
                "57edf4a22be3c955ac49da2e2107b67a",
            ),
        ] {
            for split in 0..=input.len() {
                let mut digest = Md5::new();
                digest.update(&input.as_bytes()[..split]);
                digest.update(&[]);
                digest.update(&input.as_bytes()[split..]);
                assert_eq!(
                    digest.finish().as_slice(),
                    bytes(expected),
                    "{input} split {split}"
                );
            }
        }
        let mut digest = Md5::new();
        for _ in 0..1000 {
            digest.update(&[b'a'; 1000]);
        }
        assert_eq!(
            digest.finish().as_slice(),
            bytes("7707d6ae4e027c70eea2a935c2296f21")
        );
    }
    #[test]
    fn reference_hash_preimages_match_at_every_split() {
        for line in include_str!("../tests/fixtures/hashed_index.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
        {
            let fields: Vec<_> = line.split('\t').collect();
            let input = bytes(fields[1]);
            let expected = bytes(fields[3]);
            for split in 0..=input.len() {
                let mut digest = Md5::new();
                digest.update(&input[..split]);
                digest.update(&input[split..]);
                let actual = digest.finish();
                assert_eq!(actual.as_slice(), expected);
                assert_eq!(
                    i64::from_le_bytes(actual[..8].try_into().unwrap()),
                    fields[2].parse::<i64>().unwrap()
                );
            }
        }
    }
}
