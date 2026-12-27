# Upstream MongoDB tests on distributed Mako

This gate starts three `mako-mongodb` processes, each with its own RocksDB
database and [Mako Raft peer](../../../crates/mako-mongodb/src/replica/peers.rs).
All peers run on loopback inside one build container. They form a single
replicated group. This checks process loss, election and recovery on one
host. Multi-host faults and data partitioning across shards are outside
this test.

## Verified results

Two independent runs at `f204f033187166af5349a51abb0b17d27992af5a`
used new directories and separate process groups. Each passed 53 C
driver cases covering 145 operations and five server scripts. The two
legacy exclusions are listed in each report. Repetitions for replication
and failover checks are excluded from these counts.

| Report | Primary before interruption | New primary | Time to observe new primary | Primary after full restart | Live run |
|---|---:|---:|---:|---:|---:|
| [Run 1](run-1.json) | 2 | 1 | 2.79 s | 1 | 35.733 s |
| [Run 2](run-2.json) | 2 | 1 | 2.45 s | 2 | 34.911 s |

The two runs overlapped. Live times include cluster startup and shutdown
and exclude builds. They describe these local runs only. Each node
returned the expected documents and indexes after the full restart.

## Run it

Use the repository's MongoDB build image, with Podman or Docker. The gate
owns every listener and data directory. It accepts no external server URI.
It enables test commands on the temporary processes because upstream tests
inject faults and end sessions. Run from the repository root.

```sh
set -eu
export MAKO_CONTAINER_ENGINE=podman
export MAKO_MONGODB_PIDS_LIMIT=4096
revision=$(git rev-parse HEAD)
report="distributed-$(date -u +%Y%m%dT%H%M%SZ).json"
bash scripts/mongodb_container.sh python3 -B tests/mongodb/distributed/test_accounting.py
bash scripts/mongodb_container.sh env "MAKO_MONGODB_SOURCE_REVISION=$revision" \
    python3 -Bu tests/mongodb/distributed/run_upstream.py --offline --report "/mako-target/$report"
```

The second command writes a new JSON report in `MAKO_MONGODB_TARGET_DIR`
(default `target-docker/mongodb`) only on success. Omit `--offline` to
populate missing upstream inputs when network access is available. The
[container wrapper](../../../scripts/mongodb_container.sh) configures the
native dependencies. The run needs a test-enabled build of the pinned C
driver, the pinned observer wheels, mongosh and five verified JavaScript
files from the server release. Allow additional time for a cold build.

## What executes

- [MongoDB C driver 2.6.1](https://github.com/mongodb/mongo-c-driver/tree/2.6.1/src/libmongoc/tests)
  supplies its own `test-libmongoc` executable, JSON inputs and assertion
  logic. Run all 13 files with assertion links in the [V1 register](../../../spec/mongodb/8.0/v1/register.json).
  This includes additional tests within those files. The gate requires
  the exact file verdict, expected case list, operation names in order and
  skip reasons. Only the two old aggregation tests with maximum versions
  4.2.99 and 4.3.99 may skip.
- Five [MongoDB 8.0.38 core JavaScript files](https://github.com/mongodb/mongo/tree/r8.0.38/jstests/core)
  exercise array queries, positional updates and compound multikey indexes.
  [The shell adapter](server_cases.py) verifies SHA-256 before loading each
  unchanged file with mongosh 2.14.4. Mongosh supplies callable `assert`.
  For these cases the adapter supplies the legacy `assert.eq` via strict
  equality of canonical Extended JSON. This is a selected script run,
  separate from the full Resmoke suite.
- The [distributed runner](run_upstream.py) checks the frozen three-voter
  setup and `w:3` history. It repeats the upstream `increment txnNumber`
  case by itself to preserve its final state. Each member must return
  the four published IDs `1, 2, 4, 5` and omit the aborted insert `3`.
- Kill the current primary. Keep the same PyMongo client connected and
  require discovery of a different primary. Read the transaction outcome
  on both survivors, repeat three upstream retryable insert cases and
  write a new majority-acknowledged document. The C runner has a separate
  [first-host bootstrap probe](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/tests/test-libmongoc.c#L529-L552).
  The new C process gets the surviving secondary first, followed by the
  new primary and the stopped member. The original client retains its
  connection string.
- Start `index_arr1.js` with two voters online. Observe its active index
  command while the first index is in the catalog. Restart the original
  voter on its existing data and require the script to finish. Check
  transaction rows, the majority write, indexed documents and all three
  index names directly on each node. Stop and reopen the entire group
  and repeat those checks.

The [core V1 contract gate](../validation/core-v1/README.md) remains
independent. No live MongoDB server or recorded server replies supply the
expected results here. An unexpected upstream outcome warrants review
against the specification before changing the compatibility layer.
