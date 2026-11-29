# Mako Cloud integration without physical backups

Connect Cloud's RocksDB-backed services to this repository's Rust facade. Keep
SQLite as the control-plane engine. Cloud's physical RocksDB and SQLite backup/restore
feature is being retired at the user's request. Mako's internal log recovery,
Raft snapshots and materialization checkpoints remain required implementation
mechanisms; no public RocksDB checkpoint export API is added.

- [x] Add bounded-memory raw iterator pages with forward/reverse seeks, binary
      continuation and explicit errors. Hold one relaxed HLC/routing boundary
      per iterator, reacquiring short read-only sessions for each page.
- [x] Support Cloud's 10,000-operation batches within the existing byte budgets,
      and direct RocksDB keys up to 1 MiB for escaped compound indexes.
      Expose real storage health observations needed by Cloud.
- [x] Adapt Cloud's compare-and-write to ordinary certified OCC+2PC, with definite
      conflict retries and explicit resolution of uncertain outcomes. Use the
      maintained upstream RocksDB crate only for native fixtures/offline tooling.
- [x] Retire Cloud's RocksDB and SQLite backup/restore module, commands, qualification and
      current documentation/spec promises. Keep retired evidence historical.
- [x] Build Cloud against the current Mako checkout in the container. Run
      storage conformance, large scans/batches, concurrent conditional writes,
      crash/recovery and relevant document/sync/service integration checks.
- [x] Run Mako's isolated facade/native checks and upper gate. Update both books,
      Cloud's OpenSpec/traceability and Mako's component accounting; record evidence.

Do not replace conflict detection with timestamp-only checks. Cloud's CAS needs
conditions and effects certified in one transaction; it does not request old
values inside write transactions. Remove its set_snapshot(true) call instead of
adding unused transactional snapshot behavior. Preserve the user-approved
relaxed read-only view, including late publication and routing invalidation.

Use fresh processes for native tests, preserve failed-run logs and existing
proof oracles. Keep sources unchanged while builds/tests/proofs run. No weekly
performance campaign is part of this integration.

Qualification: [recorded results](../testing/mako-cloud-compatibility/README.md).
