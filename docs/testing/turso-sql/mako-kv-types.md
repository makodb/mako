# Shared KV types and session extraction

Phase 2a starts by moving reusable transaction types and the Session trait from
`mako-rocksdb` to `mako-kv`. Coordinator ownership remains in the Rocks adapter
for the next checkpoint; phase 2a is not complete.

`mako-kv` depends only on `sto-core` with its protocol feature. It owns Error,
ErrorKind, Result and Session, and re-exports the existing transaction ID,
outcome and wire bound/row types. The generic Backend trait describes shared
coordinator readiness, attempt creation and outcome resolution.

The Rocks facade re-exports its existing public error/outcome types and
`backend::Session`. Its Backend trait still accepts existing downstream
implementations with the same column-family, write-option, begin and resolve
methods. Session methods and error formatting are unchanged. The two error
constructor helpers become public so both facades can construct those errors.
No new read, commit, rollback or retry semantics are introduced by this move.

## Validation

The existing Rocks model suite covers read dependencies, atomic batches,
commit/rollback, uncertain outcomes, cleanup, option rejection and resource
limits. It compiles its existing Backend and Session implementations through
the preserved facade paths. Commands inside the build container:

```sh
CARGO_TARGET_DIR=/build/mako-target cargo test --locked \
  --manifest-path crates/Cargo.toml -p mako-kv -p mako-rocksdb
BUILD_DIR=/build/mako-upper bash ci/upper.sh --cpus 8
```

The upper gate explicitly adds `mako-kv` to its reviewed package list, test
selection and source fingerprint. Its dependency audit still rejects native
engines, RPC and Turso. The 300-second limit, positive proofs, semantic negative
controls and scenarios remain unchanged.

| Check | Result |
| --- | --- |
| Existing Rocks model tests | 14 passed, no failures |
| Transaction thread-safety doctest | Compile-fail assertion passed |
| Bounded upper gate | Passed in 218.841 seconds against the 300-second limit |
| Upper executable tests | 179 distributed STO, 16 workspace and 29 sharding tests passed |
| Upper proofs and controls | All 70 gate stages completed, including positive proofs and semantic negative controls |
| Component inventory | Refreshed contract ownership and generated census; `--check` passed |

The upper report is
`/var/tmp/mako-turso-sql-build/mako-upper/upper/runs/20261129T054041-67oxu81k/report.json`.
It records source fingerprints, the compiled dependency graph and per-stage
results. Those source fingerprints still match the checkpoint. The component
inventory update followed the gate and passed its own check; it changes census
ownership, not protocol behavior. Logs and report checksums are in
[mako-kv-types-logs.sha256](mako-kv-types-logs.sha256).

## Next work

Extract affine coordinator workers and shared runtime ownership into `mako-kv`.
Keep Rocks-specific configuration policy and column-family adaptation in the
Rocks facade. Qualify real-adapter behavior before completing phase 2a.

Then characterize and strengthen the read model. The current client still
records OCC dependencies and validates at commit; that is not a promise of
opaque SQL results before commit. No SQL adapter uses this contract yet.
