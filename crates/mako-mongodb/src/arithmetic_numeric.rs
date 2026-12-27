//! BSON numeric conversion shared by quantile and statistical expressions.
use bson::Bson;

pub(crate) fn as_double(value: &Bson) -> Option<f64> {
    Some(match value {
        Bson::Int32(value) => f64::from(*value),
        Bson::Int64(value) => *value as f64,
        Bson::Double(value) => *value,
        Bson::Decimal128(value) => {
            let bits = u128::from_le_bytes(value.bytes());
            if bits >> 122 & 31 == 31 {
                // Decimal NaNs carry a 33-digit payload. Binary conversion
                // quiets signaling NaNs and retains the high 51 payload bits.
                let payload = bits & ((1u128 << 110) - 1);
                let payload = if payload < 10u128.pow(33) {
                    (payload >> 59) as u64
                } else {
                    0
                };
                f64::from_bits(((bits >> 127) as u64) << 63 | 0x7ff8_0000_0000_0000 | payload)
            } else {
                value.to_string().parse().expect("decimal number")
            }
        }
        _ => return None,
    })
}
