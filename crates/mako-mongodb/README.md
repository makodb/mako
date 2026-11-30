# MongoDB 8.0 compatibility

This crate implements a growing subset of the MongoDB 8.0 client API over Mako's
native Rust STO/RocksDB storage. Full support is an active goal. The current
server is a local development deployment without authentication or replication.

The [implementation plan](../../docs/architecture/mongodb-8-plan.md) records the
remaining stages. The [compatibility inventory](../../tests/mongodb/compatibility.json)
lists 160 command reference entries and explicitly marks incomplete support.
Command options and operator inventories still need a full audit.

## Run the tests

Initialize the Rust workspace's Lion dependency in a fresh worktree:

```sh
git submodule update --init src/srpc/third-party/lion
```

Use the repository's build image with Rust 1.97.1, system RocksDB, Python 3.12,
and pip. Tests run inside the container, as required by `CLAUDE.md`:

```sh
scripts/mongodb_container.sh
```

The wrapper accepts `MAKO_CONTAINER_ENGINE`, `MAKO_DOCKER_IMAGE`,
`MAKO_MONGODB_TARGET_DIR`, and `MAKO_MONGODB_CARGO_HOME` overrides. For an existing
Podman build image:

```sh
MAKO_CONTAINER_ENGINE=podman MAKO_DOCKER_IMAGE=localhost/mako-build:merge \
  scripts/mongodb_container.sh
```

The suite checks formatting, Rust tests, Clippy, and Python/Node driver scenarios
against both Mako and MongoDB 8.0.38. Reference server and Node archives have
pinned SHA-256 digests in `tests/mongodb/reference.json`. Python dependencies
and Node dependencies are pinned separately. Downloads and generated data stay
in the configured target directory. Integration logs and the result record are
written below `mongodb-results` in that directory.

## Run the development server

Inside the container:

```sh
cargo run --manifest-path crates/Cargo.toml -p mako-mongodb -- \
  --dbpath /tmp/mako-mongodb-data --bind 127.0.0.1:27017
```

Use `mongodb://127.0.0.1:27017/?directConnection=true&retryWrites=false`.
The server requires an explicit data directory and defaults to a loopback
listener. It advertises MongoDB 8.0 wire version 25, standalone topology, and
no logical session timeout. This negotiation does not claim full API support.

## Implemented subset

- BSON framing for `OP_MSG` and initial `OP_QUERY` handshakes, document sequences,
  checksum validation, message limits, and bounded nesting.
- `hello`, `isMaster`, `ping`, and the tested Stable API validation cases.
- Basic `create` and ordered/unordered `insert` operations with durable writes
  and `_id` uniqueness. Int32, Int64, Double, and Decimal128 identifiers use
  exact numeric equality while the stored document retains its original BSON
  type. Exact 16 MiB documents pass storage, restart, and driver tests,
  including documents whose identifier occupies almost the entire document.
- Object and JavaScript identifiers with scope, nested arrays, and DBRef field
  validation. Object field order participates in equality; nested numeric values
  use the same exact comparison as top-level identifiers.
- `find` with an empty filter or literal/`$eq` `_id` equality, collection scan cursors,
  document and byte batch limits, query limits, `getMore`, and `killCursors`.
- `delete` with literal/`$eq` `_id` equality, ordered/unordered batches, and write counts.
- `w: 0` and `w: 1` writes; journaled local storage. No majority or replicated
  durability claims.

Unsupported query shapes and options return errors. Updates, secondary indexes, aggregation, sessions,
transactions spanning requests, authentication, TLS, compression, change streams,
and distributed execution remain pending. Deprecated BSON wire cases and full
validation rules need further coverage. Read preferences currently cover only
the mode field on the standalone endpoint.

## Storage and connection ownership

One physical STO table contains collection catalog records and BSON documents.
Collection identifiers separate namespaces; creation and document changes share
a transaction. Committed changes use the existing STO prepare/certify/apply
protocol and synchronous RocksDB persistence. Local command transactions currently
share a gate, which favors correctness during implementation and limits throughput.

STO's encoded command allowance is 32 MiB, including record and catalog framing.
User documents remain limited to 16 MiB. Cursor reads collect at most 16 MiB of
document bytes and examine one candidate row at a time, leaving an unreturned
row for the next batch. Command BSON permits 32 KiB of envelope overhead.
Raft transport limits are separate and still need work before distributed
full-size document support can be claimed.

Numeric equality keys preserve integer precision and normalize signed zero,
infinities, NaN, and equivalent decimal representations. They retain the original
Int64 key format for exactly representable integers. Other numbers use an exact
coefficient and powers of two and five. This encoding supports equality only;
ordered index keys remain a separate task.

Identifiers larger than STO's 1 MiB key bound use a SHA-256 bucket and collision
slot. Lookups compare the complete canonical identifier within that bucket,
and insert/delete share the same storage transaction. A forced-collision test
checks that distinct identifiers cannot alias. Smaller identifiers retain their
existing inline key format, including keys exactly at the storage limit.

Each accepted connection owns its STO worker. The listener limits active
connections; idle sockets have a timeout. Server shutdown closes live sockets
before joining workers. Cursors belong to the shared server registry so a driver
can use a different pooled connection for `getMore`. Cursors expire after ten
minutes of inactivity and the registry has a fixed capacity.
