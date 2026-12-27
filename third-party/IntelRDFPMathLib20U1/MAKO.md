# Pinned decimal arithmetic library

Intel Decimal Floating-Point Math Library 2.0 Update 1, pinned to the third-party
sources shipped with MongoDB r8.0.38. `UPSTREAM.json` records the origin, tree,
source digests and retained archive digest. `SOURCES.sha256` binds the exact
upstream file bytes. The source license is in `eula.txt`; original source notices
and README are retained. Git preserves their original line endings.

The `mako-mongodb-decimal` crate builds the C sources listed in
`compiled-sources.txt` with the existing compiler. It does not install a package.
Its small C bridge accepts fixed 16-byte BID values and uses local rounding and
status arguments. Library symbols are hidden. Mako's MongoDB server implements
expression parsing, type checks and execution in Rust.

The pinned library is needed for exact observable decimal results. A separate
160-digit mathematical prototype differed from the reference by one unit in
the last digit for two logarithm values near one. The isolated library build
matched all 40 captured successful decimal outputs. That initial check is not
a complete numerical or platform audit.
