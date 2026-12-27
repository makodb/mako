# Upstream MongoDB tests on distributed Mako

Each group in this gate runs three `mako-mongodb` processes, each with its
own RocksDB database and [Mako Raft peer](../../../crates/mako-mongodb/src/replica/peers.rs).
The voters communicate over loopback inside one build container. This
checks process loss, election and recovery on one host. Multi-host faults
and data partitioning across shards are outside this test.

The [CI workflow](../../../.github/workflows/ci.yml) runs this gate with
the process integration checks. The job uses two independent three-voter
groups for the Rust sweep and uploads `mongodb-distributed` with the
case-level report.

The gate always creates fresh databases. With the current STO generation
layout, `--dbpath` contains the document database and its generation
directory. On a voter, the Raft log and member-local database stay
separate from replicated document generations. A legacy development
database with a RocksDB `CURRENT` file directly under `--dbpath` cannot
be opened in place. Preserve its original directory and use a fresh path
for this version.

## Rust driver specification gate

The [combined report](run-rust.json) is from `e227141ed5955dbe100891f6781295623ec29a69`.
It covers the [MongoDB Rust driver 3.11.0 unified tests](https://github.com/mongodb/mongo-rust-driver/tree/ea756de533cd682fc8b47d56ae8e11707c0a861f/spec),
the C driver selection and the five server scripts. The deployment uses a
single replica set per test group, unauthenticated clients and test commands.
The Rust driver reads the server's own topology, version and parameters.

The combined gate took 143.7 seconds, including 106.2 seconds for the Rust
sweep with four workers. It passed 53 C driver cases and five scripts.
The client observed voter 0 replace voter 1 as primary in 2.18 seconds.
A separate six-worker Rust run with external networking disabled took
75.7 seconds and matched every case status and skip reason. An independent
C and JavaScript run passed the same selection in 34.9 seconds. These local
times include process startup and shutdown and exclude builds.

| Rust unified test disposition | Cases | Evidence |
|---|---:|---|
| Passed | 1,211 | 2,780 top-level operations declared across passing cases |
| Failed or blocked | 0 | The gate exits nonzero on either outcome |
| Skipped by the upstream runner | 511 | 157 cases using unsupported operations, 71 in files skipped by the driver, 16 manual skips, 120 topology restrictions, 86 version restrictions, 58 authentication requirements, 3 server parameter requirements |
| Excluded by profile | 601 | 438 client-side encryption, 85 GridFS, 40 load balancing, 32 OpenTelemetry, 6 OIDC |
| **Total** | **2,323** | **578 unified integration files** |

The [inventory](rust_inventory.py) accounts for all 1,357 JSON files under
`spec/`. It assigns 404 files to 21 native runner functions and excludes
174 unified files by profile. The other 779 files include runner self-tests,
fixtures and inputs outside the unified format. Their file-level reasons are
in `rust.inventory`. Handwritten Rust tests, such as prose tests, are outside
this census. A pass may cover driver behavior such as local validation.
The operation count measures declared steps, including test controls.
It cannot be used as a count of server requests or distinct server features.

| Selected Rust suite | Passed | Driver skips |
|---|---:|---:|
| CRUD | 273 | 170 |
| Retryable reads | 260 | 86 |
| Retryable writes | 100 | 42 |
| Transactions, base and convenient APIs | 200 | 87 |
| Sessions | 33 | 6 |
| Other selected suites | 345 | 120 |

### How the Rust gate decides

The [build script](rust_build.py) verifies the archive by SHA-256 and checks
the extracted tree on cache hits. It builds the library tests with the
original Cargo lockfile, default features and `tracing-unstable`. The
[adapter](rust_runner.py) checks exact libtest names and selects each original
file with `TEST_FILE`. The runner supplies all test operations, assertions,
setup, skip conditions and outcome checks. Each worker uses an independent
three-voter Mako group and checks the frozen bootstrap and `w:3` histories.
Each native process gets one Tokio worker to avoid background connection pool
tasks racing runtime shutdown. Tests on a given group run serially.

The driver's [test loop](https://github.com/mongodb/mongo-rust-driver/blob/ea756de533cd682fc8b47d56ae8e11707c0a861f/driver/src/test/spec/unified_runner/test_runner.rs)
logs case starts and skips. Match the file identity, ordered descriptions,
skip reasons and exact libtest result. Libtest alone can report success when
a filename matches nothing. A changed skip list or reason fails the gate
even if totals match. The pinned skip digest covers file path, case index
and reason, omitting the server's complete parameter dump.

After a panic, the current case fails. The next case's start or skip proves
the previous case finished its assertions. Discard the interrupted group
and select unvisited cases with the native `TEST_DESCRIPTION` filter. Its
substring matches can overlap. Count each file and case index only once.
Report conflicting outcomes as failures and unreachable cases as blocked.
The gate also fails on timeouts and missing or malformed receipts. A normal
pass requires every selected file to complete and the expected coverage to
match. The original test sources and expected replies remain unchanged.

The combined run separately repeats the Rust `increment txnNumber` case and
checks its published outcome on all three voters. It repeats the three
Rust retryable insert cases with the former primary offline. These four
repetitions are separate from the 1,211 passes. The first integration run
exposed eleven failing cases in the compatibility layer's test commands.
The fixes implement transaction fault labels and error names from the
[transaction tests](https://github.com/mongodb/mongo-rust-driver/tree/ea756de533cd682fc8b47d56ae8e11707c0a861f/spec/transactions/unified)
and [convenient API tests](https://github.com/mongodb/mongo-rust-driver/tree/ea756de533cd682fc8b47d56ae8e11707c0a861f/spec/transactions-convenient-api/unified).
The `testVersion2` probe now exercises the [Stable API strict rejection](../../../spec/mongodb/8.0/mongo80/api_peer.py)
when test commands are enabled. Production listeners keep the default
unknown-command behavior.

## Earlier C driver and server script results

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
bash scripts/mongodb_container.sh python3 -B -m unittest discover \
    -s tests/mongodb/distributed -p 'test_*.py'
bash scripts/mongodb_container.sh env "MAKO_MONGODB_SOURCE_REVISION=$revision" \
    python3 -Bu tests/mongodb/distributed/run_upstream.py --offline --report "/mako-target/$report"
```

The default `--suite all` runs the combined gate. Use `--suite rust` for
the independent specification sweep or `--suite c-js` for the original
C and JavaScript gate. The Rust sweep uses four groups by default.
Set `--rust-jobs 1` for a single group at a time, or increase up to eight.
Each job starts three processes and uses its own temporary stores.

The second command creates a JSON report in `MAKO_MONGODB_TARGET_DIR`
(default `target-docker/mongodb`). Choose a fresh report name for each run.
Check the exit status and top-level `verdict`. A completed sweep records
failed and blocked cases even when the gate exits nonzero. Setup failures,
such as a missing archive, can end the run before a report is created.

Omit `--offline` once to populate missing inputs. The [container wrapper](../../../scripts/mongodb_container.sh)
configures the native dependencies. A cold combined run needs the Rust
driver archive and locked Cargo dependencies, a test-enabled build of the
pinned C driver, the pinned observer wheels, mongosh and five verified
JavaScript files from the server release. Allow extra time for builds.

## C driver and JavaScript checks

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
