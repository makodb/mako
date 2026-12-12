# Recovery of saved native SQL transactions

Four histories from the earlier combined native run recover successfully on
independent copies. Each original transaction resolves to the same decision
before and after read-only SQL inspection. Original and preserved history
files retain their hashes. No failed SQL is replayed.

These results establish recovery of the saved decisions. They do not explain
the original RPC failures or turn the failed native tests into passes.

| Original failure | Transaction | Recovered decision | Read-only inspection |
|---|---|---|---|
| RocksDB rollback reader, group 0 | `0:0:4056493960199395325:1` | Commit | Table `t` exists with zero rows |
| RocksDB window allocation | `0:0:3176172111682089946:1` | Commit | `mako_window_input` contains 1, 2 and 3 |
| RocksDB window access, group 4 | `0:0:6153070761341829226:1` | Abort | Input and result tables exist; input contains 1, 2 and 3 |
| Masstree rollback reader, group 2 | `0:0:6065956212301037785:1` | Commit | The initialized catalog contains no SQL objects |

The window reads are exploratory observations. The rollback-reader cases
assert the expected catalog contents. All four recovery peers shut down
cleanly. The terminal record is `sql-saved-native-recovery-02.json`; source,
configuration, executable and history identities are recorded in
`sql-saved-native-recovery-preparation-02.json`.

## Original evidence

The RocksDB rollback-reader failure occurs during fixture setup after two
matching observations. The window allocation and access failures occur after
27 and 31 matching observations. Their preserved WALs contain the selected
Commit or Abort decision and completion records from both participants.

The Masstree failure occurs during catalog initialization, before any fixture
observation. Its copied WAL contains six checksum-verified records: the
coordinator's Begin, PrepareWriter, Commit decision and local completion;
the other participant has a PrepareWriter record. No remote completion appears
in that WAL inspection. SST contents were not decoded, so this alone does not
prove that the completion was absent from all durable storage.

The original histories and read-only journal inspections are retained in:

| Record | Evidence |
|---|---|
| `sql-rollback-reader-unknown-commit-01.json` | First RocksDB setup failure and 70 preserved files |
| `sql-native-setup-failures-01.json` | Window failures and corrected RocksDB DDL timeout |
| `sql-masstree-rollback-reader-unknown-commit-01.json` | Masstree catalog failure and 70 preserved files |
| `sql-rollback-reader-journal-inspection-01.json` | First RocksDB transaction's journal records |
| `sql-window-allocation-journal-inspection-01.json` | Window allocation journal records |
| `sql-window-access-journal-inspection-01.json` | Window access journal records |
| `sql-masstree-rollback-reader-journal-inspection-01.json` | Masstree transaction's journal records |
| `sql-masstree-rollback-reader-transport-context-01.json` | File timestamps and sampled shared network/cgroup context |

WAL file presence and modification times do not establish when a particular
sync returned or whether a completion reply arrived. Shared network counters
also include concurrent work. Further observation now captures per-socket TCP
metadata for the native test endpoints in
`sql-native-socket-observations-02.jsonl`, alongside the second broad run's
shared counters. It starts after the historical failures and records no packet
payloads.

## Recovery setup corrections

The first rollback-reader recovery stops before opening a database because
the saved endpoint is still occupied. The first window recovery then rejects
its copied database path before peer readiness. The original path was a
relative symlink to `data.mako/generation-0`; the archival copy had materialized
it as a directory. Mako correctly rejects that replacement.

The successful preparation makes fresh copies with symlinks preserved, checks
every file hash and link target, and verifies that every copied link resolves
inside its own copy. It does not change the failed copies. Each recovery waits
for its saved endpoints before starting. Readiness, CLI operations and cleanup
retain their 30-, 60- and 30-second bounds. Two endpoint waits last approximately
65 and 60 seconds; they occur before database startup and do not extend a
transaction deadline.

The broader corrected native runner separately stops at setup because its
output path names the preceding run's existing artifact directory. No corrected
broad case executes in that attempt. `sql-corrected-native-regressions-setup-01.json`
retains the failure and driver. The corrected driver uses a new output directory,
waits for the four recoveries to finish, and starts in
`sql-corrected-native-regressions-02.json`. It inherits both focused DDL timeouts
and preserves the original 180-second case deadline.
