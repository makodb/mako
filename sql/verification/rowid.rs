//! Signed rowid to ordered word and back. The gate checks both expressions
//! against mako-sql-storage. Standard big-endian byte conversion and the
//! eight-byte length check are outside these arithmetic proofs.
use vstd::prelude::*;

verus! {
pub open spec fn ordered(value: i64) -> u64 {
    ((value as u64) ^ (1u64 << 63))
}

pub open spec fn decoded(word: u64) -> i64 {
    (word ^ (1u64 << 63)) as i64
}

pub proof fn order_and_inverse(a: i64,b: i64,word: u64)
    ensures
        (a < b <==> ordered(a) < ordered(b)),
        decoded(ordered(a)) == a,
        ordered(decoded(word)) == word,
{
    assert((a < b <==> ((a as u64) ^ (1u64 << 63)) < ((b as u64) ^ (1u64 << 63))))
        by(bit_vector);
    assert(((((a as u64) ^ (1u64 << 63)) ^ (1u64 << 63)) as i64) == a) by(bit_vector);
    assert((((word ^ (1u64 << 63)) as i64 as u64) ^ (1u64 << 63)) == word) by(bit_vector);
}
}
