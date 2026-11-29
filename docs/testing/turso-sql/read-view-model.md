# Retained-view capture and certification model

The first candidate model passes. The verified `read_view::Round` requires all
participant captures before validation begins, then one successful check for
every participant before it reports ready. Missing, duplicate, out-of-phase or
failed replies refuse the round permanently. Its contracts specify exact member
state changes and require successful admission when the stated conditions hold.

`same_view` requires matching captured/current generations, matching storage
epochs and no outstanding writer. A separate lemma proves that a monotone
generation equal at capture and check is also equal at an intervening common
capture cut. Storage must establish the inputs and retain the actual snapshots;
this module does not supply that implementation.

## History model

The executable history model explores capture and certification against two
successive distributed writers. Each writer locks both participants before
installing either value, installs in either order, and retains locks until all
installations finish. Reader captures and checks interleave with these steps.
It explores 672 states and reaches 9 successful capture states. Every successful
view equals the state at the last capture and a complete writer state.

The model calls the verified predicate and checks the actual Round transitions.
It finds counterexamples when any of these rules is removed:

- Capturing every participant before checks begin.
- Rejecting a changed generation.
- Rejecting outstanding writers during a partial install.

This finite exploration assumes two known participants, monotone generations
and correct lock retention. It does not cover arbitrary topology, overlapping
nonconflicting writers, adapter memory ordering, immutable-snapshot retention,
transport failure, recovery or SQL lifecycle behavior. Those remain concrete
qualification requirements.

## Verification

The bounded upper gate passed all 78 stages in 235.370 seconds, under the
unchanged 300-second limit. Its production protocol proof now verifies 53
obligations. Seven added proof controls reject ignored generation/epoch/writer
facts, an omitted capture barrier, a failed check treated as success, refusal
of every otherwise valid round, and publication before all checks.

The four executable tests passed, including the finite histories and their
semantic controls. The full upper run also passed 183 distributed STO, 16
workspace and 29 sharding tests. Proof/test minima were increased; no existing
proof, control, scenario or dependency restriction was removed.

Report:
`/var/tmp/mako-turso-sql-build/mako-upper/upper/runs/20261129T063516-7zv7p4v0/report.json`.
All recorded source fingerprints still match the checkpoint. Logs, initial
proof syntax failures and the passing proof/gate runs are retained in
[read-view-model-logs.sha256](read-view-model-logs.sha256).

## Storage and runtime work next

The model treats generation, epoch and pending-writer facts as one checked
state. A concrete adapter must justify their observation order. In particular,
reading an old generation and then observing zero writers after a concurrent
installation can give a false certificate. Test the metadata reads with a writer
forced between them. Checking writer reservations before generation, followed
by the epoch, is a candidate ordering to qualify, not an assumed guarantee.

Rocks already retains immutable participant snapshots and tracks an engine-wide
generation and write reservations. Add a checked retained-view operation to the
shared storage contract and bind each reply to the attempt, owner and routing
context. Masstree needs qualified historical visibility and retention as well.

The runtime currently abandons inactive executing participants after 30 seconds.
A pinned SQL view therefore needs explicit lifetime management, including idle
connections and failures. Read-only completion also needs a checked no-writes
path for a certified historical view: validating against the latest rows would
incorrectly reject reads merely because subsequent writers committed. Writing
attempts must retain the existing global lock/validation and durable decision
protocol. Neither new behavior is implemented by this model checkpoint.
