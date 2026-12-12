# Logical write failures and statement rollback

Status: isolated frontend correction; native Mako verification remains open.
This does not raise the current 1 MiB record limit.

The full Mako corpus found three oversized-record savepoint failures. The
unchanged captured runner reproduces four reduced INSERT/UPDATE panics inside
BEGIN or SAVEPOINT; two autocommit controls return `TooBig` normally.
`sql-record-limit-before-02.json` retains those results and their histories.

A logical provider's write-generation marker records attempts, including
rejected or later-undone writes. Cancellation relies on that contract. The
frontend also used the marker to assert that a single-row statement without
a statement savepoint had not written before an ordinary error. Mako rejects
an oversized record after advancing the marker, exposing that assertion.

The issue also affects partial writes. A SQL row can require several KV
operations. REPLACE may remove the old row before its insertion fails, even
when the pager's statement-journal analysis permits omitting a savepoint.

The isolated draft `/build/turso-logical-write-rollback-draft` starts at frontend
commit `8f233f15a316f3c356fe762394adbc07881d08d2`. Its model injects `TooBig` at
the logical insertion boundary, either before changing data or after staging
the new row. Twelve tests cover INSERT, UPDATE and REPLACE inside BEGIN and
SAVEPOINT. They verify earlier uncommitted work, the old row, continued use of
the transaction, and committed data through another connection.

Before the correction, all twelve fail: eight INSERT/UPDATE cases panic and
four REPLACE cases retain an incorrect replacement or lose the old row.
`sql-logical-write-failure-before-01.json` and its archive retain the source,
executable, and failures.

The correction opens statement rollback protection for logical SQL writers,
including single-row writes that pager-specific analysis optimizes. It leaves
the attempted-write marker and BLOB-handle lifetime unchanged. Existing rules
for interrupts, allocation failures and conflict actions still determine
whether the whole transaction must end.

`sql-logical-write-failure-after-01.json` passes all twelve cases with the same
fixture. The regression run then passes 199 logical-storage tests and 293
statement lifecycle, reset, transaction-error, statement-journal, external API,
native-extension and BLOB tests. Those are model/native-Turso results; they do
not establish corrected behavior on either Mako engine.

The remaining checks are the original oversized-record reproductions on real
Mako, REPLACE preservation with real trees, both storage engines, callback
error compatibility, and allocation/cancellation during savepoint setup and
cleanup. Larger-record representation and reclamation remain separate work.
Run the focused frontend regression with:

```sh
cargo test --locked -p core_tester --features io_memory_yield \
  --test integration_tests logical_record_failure_ -- --test-threads=1
```
