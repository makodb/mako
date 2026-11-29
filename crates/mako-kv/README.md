# Shared Mako client transactions

This package owns the reusable session, error, transaction identity and outcome
types extracted from `mako-rocksdb`. Its default dependency is `sto-core` with
the protocol feature. It does not build an engine, RPC transport or SQL frontend.

`mako-rocksdb` re-exports the existing public types and `backend::Session`.
Its `backend::Backend` retains column-family and write-option adaptation, so
existing downstream implementations keep their entry point.

The generic `Backend` contract describes shared coordinator resources. Moving
the affine runtime implementation here is the next extraction step. Current
reads retain the Rocks adapter's OCC semantics; an opaque pre-commit read view,
continuation cursors and savepoint effects are not implemented by this move.
SQL result delivery remains disabled until those guarantees are qualified.

See the [SQL implementation plan](../../docs/plans/turso-sql.md).
