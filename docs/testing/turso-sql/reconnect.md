# Closed RPC connections during SQL recovery

After resolving a saved Commit on a copy of a failed SQL history, a new CLI
process could not complete its read. The surviving peer reused a cached SRPC
client whose connection to the previous CLI process had closed. The second
operation reported UnknownCommit and kept its original transaction identity.
The failed copy and that identity remain in `sql-journal-recovery-01.json`.

The runtime now checks whether a cached connection is connected before returning
it. A closed entry is removed and the next request connects to the same endpoint
within its original deadline. This happens before sending the request. The
failure handling for sent requests, including uncertain decisions, is unchanged.

The regression succeeds on its first request, deliberately closes the cached
client, then sends a second request through a one-entry cache. It fails on the
unchanged production code and passes after the fix. It also checks that exactly
two requests were delivered and the replacement occupies the same cache slot.
The negative-control executable and log are archived in
`sql-reconnect-baseline-01.json`.

All five RPC tests pass in fresh processes. They include connection contention,
cache capacity, owned payloads across threads and unknown outcomes after a
sent decision times out. Strict runtime Clippy passes with both engine feature
sets. These results are recorded in `sql-reconnect-focused-01.json` against
955 frozen inputs.

The process check copies the original failed history before recovery. Three
fresh CLI processes resolve the original transaction as Commit, read `sum(v)=11`
and `journal_mode=wal`, then resolve that same transaction as Commit again.
The surviving peer runs the fixed code. All operations succeed and every file
in the original history remains byte-for-byte unchanged. The process binaries,
configuration hashes, original hashes and output are retained in
`sql-journal-recovery-02.json`. The aggregate record is
`sql-reconnect-qualified-01.json`.

This fixes reuse of a closed cached connection. It does not explain the original
Busy result or the local completion deadline that produced the first uncertain
Commit. Those failures and their exact executables remain preserved. Six journal
matrices and SQL strict Clippy passed on the preceding diagnostic checkpoint,
recorded in `sql-journal-final-qualified-01.json`. The full combined SQL gate
must still run after this transport fix is integrated.
