# Local BSON string representation

This directory is the MIT-licensed `bson` 2.15.0 crate, with its upstream
license and source retained. Mako's MongoDB compatibility layer needs to retain
arbitrary bytes in BSON string values: MongoDB can accept those values and
produce them through byte-oriented string operations.

Local changes add `Bson::RawString(Vec<u8>)`, `from_string_bytes` and
`as_string_bytes`. Valid UTF-8 normalizes to the existing `Bson::String` variant.
Both variants report BSON type String. The raw variant has explicit debug,
display and hash handling. Extended JSON conversion uses a diagnostic
`$makoRawString` object containing hexadecimal bytes; this is not a wire format
or an interoperable Extended JSON representation.

Serde serialization/deserialization and conversion to upstream `RawBson`
explicitly reject the new variant. Mako's codec owns its byte-preserving wire
representation; generic serializers must not silently convert it to a different
BSON type. Upstream borrowed raw string APIs remain strict UTF-8.

The changes are confined to `src/bson.rs`, `src/de/error.rs`, `src/de/serde.rs`,
`src/ser/serde.rs` and `src/raw/bson.rs`. The server must separately audit its
string classification, comparisons, indexes, memory accounting and operators.
