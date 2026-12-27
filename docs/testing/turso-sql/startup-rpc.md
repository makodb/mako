# SQL startup RPC diagnostics

The second retained Masstree collation failure stopped during catalog
initialization, before SQL ran. Transaction `0:0:12786153401813884298:1`
had a saved Commit, but participant 1 returned `Transport: RPC deadline elapsed`
while completing it. Its original history and verified copy remain frozen.

The error code narrows the request path. A direct timeout of the coordinator's
`TransactionAction::Decide` RPC becomes `Unknown`. Here the transport error
arrived inside the participant's response. Before installing a completion,
the participant asks the coordinator for its saved decision through
`TransactionOutcome`, with a separate two-second timeout. The source-based
inference is that this nested lookup timed out. The original logs do not show
why its response missed the deadline.

RPC wait errors now retain the original request action, transaction identity,
participant sequence where applicable, destination endpoint, wait duration,
configured timeout and remaining wait budget. They distinguish a disconnected
reply channel from an expired deadline. The shared context contains no SQL
keys or values. Local participant wait diagnostics keep their existing format.

The transport still closes a failed connection and preserves uncertain-effect
error codes. It does not retry the operation or change the timeout. A nested
lookup failure retains its own context when returned through the outer
completion response.

The strengthened timeout regression fails against the old implementation and
passes with the new diagnostics. Thirteen default runtime tests pass, including
the shared-context tests, followed by the new nested-lookup test. These cover
channel loss, payload omission, late replies, unchanged received errors and
uncertain completion. The nested test uses real SRPC sockets and controlled
handlers, without a database engine.

All six RPC tests also pass with the native feature profile. Strict owned-code
Clippy passes for the runtime and KV history target. The first KV lint command
omitted `test-hooks` and exposed three existing conditional unused imports;
the corrected feature profile passes without changing those files.

The native characterization keeps a peer process alive while replacing the
coordinator listener. Four write sessions commit 32 scoped writes, checking
each through certified metadata reads; a fifth open checks all persisted
values. This exercises the decision lookup across listener replacement without
compiling or running the SQL frontend. It passes on Masstree in 11.61 seconds
and RocksDB in 10.57 seconds. Fresh successful
histories do not explain or close either original Masstree failure.

From the repository root inside the container, with the native link environment:

```sh
cargo test --locked --manifest-path crates/Cargo.toml -p mako-runtime --lib
MAKO_KV_HISTORY_ENGINE=masstree cargo test --locked --manifest-path crates/Cargo.toml \
  -p mako-kv --features masstree-engine --test read_histories \
  startup::scoped_commit_after_coordinator_restart_keeps_the_live_peer -- --exact
```

The first build exhausted local disk before running a test. Inactive build
artifacts were archived with hash checks and their paths retained through
symlinks. The runtime dependency cache now resides on the workspace filesystem,
so large static packaging outputs no longer fill the local cache filesystem.
Native input archives and frozen histories were not moved. The evidence also
retains a corrected test-only wire-field compile error; neither failed build
counts as qualification.

See the [evidence hashes](startup-rpc-logs.sha256) and
[remaining compatibility work](../../plans/turso-sql.md#current-work).
