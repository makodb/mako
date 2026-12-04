# Local changes to pcre2 0.2.11

Source: the crates.io release pinned by checksum
`9e970b0fcce0c7ee6ef662744ff711f21ccd6f11b7cf03cd187a80e89797fc67`.
The native PCRE2 library and its build configuration are unchanged.

`Regex::captures_read_utf8_at` accepts an immutable `&str`, checks the start
offset, and uses `PCRE2_NO_UTF_CHECK` to avoid scanning the remaining subject for
UTF-8 validity on every match. Unicode matching semantics remain enabled. An
offset inside a code point falls back to the existing checked matcher. Capture
results remain byte slices, including patterns that split a code point with `\C`.

The existing byte API is unchanged. Mako uses the new method only after validating
the input once with `std::str::from_utf8`; invalid input follows the existing byte
path so reference error behavior is preserved.

See the match-time `PCRE2_NO_UTF_CHECK` contract in the
[PCRE2 API documentation](https://www.pcre.org/current/doc/html/pcre2api.html).
