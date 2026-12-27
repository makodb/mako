//! Safe, owned buffers around the installed compressors' stable C APIs.
//! Bounds apply before allocations and before crossing the native boundary.
use std::ffi::{c_int, c_uint, c_ulong, c_ulonglong, c_void};
use std::fmt;

pub const MAX_PAYLOAD: usize = 48_000_000 - 16;
const MAX_COMPRESSED: usize = MAX_PAYLOAD + MAX_PAYLOAD / 6 + 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Algorithm {
    Snappy = 1,
    Zlib = 2,
    Zstd = 3,
}

impl Algorithm {
    pub fn from_id(id: u8) -> Option<Self> {
        match id {
            1 => Some(Self::Snappy),
            2 => Some(Self::Zlib),
            3 => Some(Self::Zstd),
            _ => None,
        }
    }

    pub fn from_name(name: &[u8]) -> Option<Self> {
        match name {
            b"snappy" => Some(Self::Snappy),
            b"zlib" => Some(Self::Zlib),
            b"zstd" => Some(Self::Zstd),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Snappy => "snappy",
            Self::Zlib => "zlib",
            Self::Zstd => "zstd",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Limit,
    Allocation,
    InvalidData,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Limit => "wire compression size exceeds its bound",
            Self::Allocation => "cannot allocate a wire compression buffer",
            Self::InvalidData => "invalid compressed wire payload",
        })
    }
}

impl std::error::Error for Error {}

extern "C" {
    fn compressBound(source_len: c_ulong) -> c_ulong;
    fn compress2(
        dst: *mut u8,
        dst_len: *mut c_ulong,
        src: *const u8,
        src_len: c_ulong,
        level: c_int,
    ) -> c_int;
    fn uncompress(dst: *mut u8, dst_len: *mut c_ulong, src: *const u8, src_len: c_ulong) -> c_int;
    fn snappy_max_compressed_length(source_len: usize) -> usize;
    fn snappy_compress(src: *const u8, src_len: usize, dst: *mut u8, dst_len: *mut usize) -> c_int;
    fn snappy_uncompressed_length(src: *const u8, src_len: usize, length: *mut usize) -> c_int;
    fn snappy_uncompress(
        src: *const u8,
        src_len: usize,
        dst: *mut u8,
        dst_len: *mut usize,
    ) -> c_int;
    fn ZSTD_compressBound(source_len: usize) -> usize;
    fn ZSTD_compress(
        dst: *mut c_void,
        dst_capacity: usize,
        src: *const c_void,
        src_len: usize,
        level: c_int,
    ) -> usize;
    fn ZSTD_decompress(
        dst: *mut c_void,
        dst_capacity: usize,
        src: *const c_void,
        src_len: usize,
    ) -> usize;
    fn ZSTD_getFrameContentSize(src: *const c_void, src_len: usize) -> c_ulonglong;
    fn ZSTD_isError(code: usize) -> c_uint;
}

fn buffer(length: usize) -> Result<Vec<u8>, Error> {
    // Even an empty result has a valid writable address at the C boundary.
    let length = length.max(1);
    let mut output = Vec::new();
    output
        .try_reserve_exact(length)
        .map_err(|_| Error::Allocation)?;
    output.resize(length, 0);
    Ok(output)
}

pub fn compress(input: &[u8], algorithm: Algorithm) -> Result<Vec<u8>, Error> {
    if input.len() > MAX_PAYLOAD {
        return Err(Error::Limit);
    }
    // SAFETY: These functions only compute a bound from the validated length.
    let capacity = unsafe {
        match algorithm {
            Algorithm::Snappy => snappy_max_compressed_length(input.len()),
            Algorithm::Zlib => compressBound(input.len() as c_ulong) as usize,
            Algorithm::Zstd => ZSTD_compressBound(input.len()),
        }
    };
    if capacity > MAX_COMPRESSED {
        return Err(Error::Limit);
    }
    let mut output = buffer(capacity)?;
    // SAFETY: Input and output are disjoint live allocations. Each C API gets
    // their actual byte lengths, and each mutable length points to a live local.
    let written = unsafe {
        match algorithm {
            Algorithm::Snappy => {
                let mut written = capacity;
                if snappy_compress(
                    input.as_ptr(),
                    input.len(),
                    output.as_mut_ptr(),
                    &mut written,
                ) != 0
                {
                    return Err(Error::InvalidData);
                }
                written
            }
            Algorithm::Zlib => {
                let mut written = capacity as c_ulong;
                if compress2(
                    output.as_mut_ptr(),
                    &mut written,
                    input.as_ptr(),
                    input.len() as c_ulong,
                    -1,
                ) != 0
                {
                    return Err(Error::InvalidData);
                }
                written as usize
            }
            Algorithm::Zstd => {
                let written = ZSTD_compress(
                    output.as_mut_ptr().cast(),
                    capacity,
                    input.as_ptr().cast(),
                    input.len(),
                    3,
                );
                if ZSTD_isError(written) != 0 {
                    return Err(Error::InvalidData);
                }
                written
            }
        }
    };
    if written > capacity {
        return Err(Error::InvalidData);
    }
    output.truncate(written);
    Ok(output)
}

pub fn decompress(input: &[u8], expected: usize, algorithm: Algorithm) -> Result<Vec<u8>, Error> {
    if input.len() > MAX_PAYLOAD || expected > MAX_PAYLOAD {
        return Err(Error::Limit);
    }
    // SAFETY: These parsers read only the supplied input slice and write a size
    // to a live local. They never receive a destination allocation here.
    unsafe {
        match algorithm {
            Algorithm::Snappy => {
                let mut length = 0;
                if snappy_uncompressed_length(input.as_ptr(), input.len(), &mut length) != 0
                    || length != expected
                {
                    return Err(Error::InvalidData);
                }
            }
            Algorithm::Zstd => {
                let length = ZSTD_getFrameContentSize(input.as_ptr().cast(), input.len());
                // UNKNOWN and ERROR are the two largest unsigned values. Both
                // leave validation to bounded decompression below.
                if length < u64::MAX - 1 && length < expected as u64 {
                    return Err(Error::InvalidData);
                }
            }
            Algorithm::Zlib => (),
        }
    }
    let mut output = buffer(expected)?;
    // SAFETY: The validated output capacity is allocated and initialized. The
    // read-only input cannot alias it. C APIs receive at most that capacity.
    let written = unsafe {
        match algorithm {
            Algorithm::Snappy => {
                let mut written = expected;
                if snappy_uncompress(
                    input.as_ptr(),
                    input.len(),
                    output.as_mut_ptr(),
                    &mut written,
                ) != 0
                {
                    return Err(Error::InvalidData);
                }
                written
            }
            Algorithm::Zlib => {
                // zlib uses a private one-byte buffer when destLen is zero,
                // which can hide a one-byte result. Our allocated byte lets
                // us observe that result and reject the length mismatch.
                let mut written = expected.max(1) as c_ulong;
                if uncompress(
                    output.as_mut_ptr(),
                    &mut written,
                    input.as_ptr(),
                    input.len() as c_ulong,
                ) != 0
                {
                    return Err(Error::InvalidData);
                }
                written as usize
            }
            Algorithm::Zstd => {
                let written = ZSTD_decompress(
                    output.as_mut_ptr().cast(),
                    expected,
                    input.as_ptr().cast(),
                    input.len(),
                );
                if ZSTD_isError(written) != 0 {
                    return Err(Error::InvalidData);
                }
                written
            }
        }
    };
    if written != expected {
        return Err(Error::InvalidData);
    }
    output.truncate(written);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compression_buffers_handle_empty_and_large_payloads() {
        let mut state = 0x1234_5678u32;
        let random: Vec<_> = (0..1_048_576)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            })
            .collect();
        for algorithm in [Algorithm::Snappy, Algorithm::Zlib, Algorithm::Zstd] {
            for size in [0, 1, 255, 65_536, random.len()] {
                for input in [&random[..size], &vec![0; size]] {
                    let encoded = compress(input, algorithm).unwrap();
                    assert_eq!(decompress(&encoded, size, algorithm).unwrap(), input);
                    assert!(decompress(&encoded, size + 1, algorithm).is_err());
                    if size != 0 {
                        assert!(
                            decompress(&encoded, size - 1, algorithm).is_err(),
                            "{algorithm:?} accepted {size} bytes in a smaller result"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn declared_lengths_are_bounded_before_allocation() {
        let oversized = vec![0; MAX_PAYLOAD + 1];
        for algorithm in [Algorithm::Snappy, Algorithm::Zlib, Algorithm::Zstd] {
            assert_eq!(compress(&oversized, algorithm), Err(Error::Limit));
            assert_eq!(decompress(&oversized, 0, algorithm), Err(Error::Limit));
            for size in [MAX_PAYLOAD + 1, usize::MAX] {
                assert_eq!(decompress(&[], size, algorithm), Err(Error::Limit));
            }
        }
    }

    #[test]
    fn truncated_streams_never_produce_partial_results() {
        for algorithm in [Algorithm::Snappy, Algorithm::Zlib, Algorithm::Zstd] {
            let original = b"a complete compressed message";
            let encoded = compress(original, algorithm).unwrap();
            for size in 0..encoded.len() {
                assert!(decompress(&encoded[..size], original.len(), algorithm).is_err());
            }
            let mut trailing = encoded;
            trailing.extend_from_slice(b"junk");
            let result = decompress(&trailing, original.len(), algorithm);
            if algorithm == Algorithm::Zlib {
                assert_eq!(result.unwrap(), original);
            } else {
                assert!(result.is_err());
            }
        }
    }
}
