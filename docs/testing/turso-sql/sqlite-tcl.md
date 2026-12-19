# Public SQLite Tcl regression tests on Mako

The first survey selected 50 files from the 1,164 top-level `.test` files
in the SQLite 3.50.4 source archive. The directory also contains drivers,
permutations and files that return without running tests. File count
does not measure assertion coverage. The survey used frontend tree
`31ac052187fb2a1d0a2e839ddc33da6ebe5a071a` and the production SQL
adapter on the in-memory transaction provider. Native execution and
the rest of the public suite remain open.

## Results

Stock SQLite ran 2,921 named assertions successfully across 49 files.
The original `alias.test` returns before its first assertion on all paths.
Fifteen files passed end to end. See the [per-file counts](sqlite-tcl.tsv)
and [checksums of the source, commands and results](sqlite-tcl-logs.sha256).

| Outcome for a stock assertion | Count |
| --- | ---: |
| Passed with all three providers | 2,294 |
| Both SQLite paths passed and Mako failed | 200 |
| The binding control failed or missed the assertion | 386 |
| Both SQLite paths passed and Mako did not finish the assertion or reach it | 41 |

The categories are exclusive. Names that occur more than once are matched
by occurrence within each file. The counts include work completed before
a file stopped. A file passes only when all three runs finish successfully
with identical nonempty ordered assertion lists and no omissions. The
testfixture's final memory accounting check is outside these counts.

- All 83 assertions in `insert.test`, 46 in `unique.test` and 36 in
  `altertrig.test` passed. The adapter also passed `index2.test`.
- `index.test` had 113 matches, six Mako failures and one control gap.
  Differences include reserved object names, missing indexes and the
  error on a TEMP index over a persistent table. The missing search
  counter also fails on the binding control.
- `alterdropcol2.test` had nine differences in error text, including
  diagnostics for primary keys, unique constraints, indexes and views.
  Assertion failures can cascade within a file.
- On the model, `table.test` timed out while creating 2,000 tables and
  `select2.test` timed out at `select2-3.2a`. The model stopped at
  `PRAGMA locking_mode` in `select1.test` after 173 matches.
- The remaining binding gaps include testfixture-only optimizer controls,
  virtual table modules, fault injection and clock overrides. No gap
  counts as a pass. For example, the reference asserts fixed timestamps
  while the standalone binding observes actual time.

## Reproduction

Use the Ubuntu 24.04 build container with `tcl-dev`, the prepared frontend
and a build directory accessible to an unprivileged child. The recorded
run used Tcl 8.6.14 extracted from Ubuntu packages in the build volume.
For a custom Tcl installation, put `tclsh8.6` on PATH and set
`SQLITE_TCL_CONFIG` to the matching `tclConfig.sh`. The first invocation
downloads the [pinned full source archive](../../../dependencies/sqlite-oracle/pin.toml),
checks the checksum and revision, and builds SQLite's testfixture. The
cache lives under `$SQL_BUILD_DIR/sqlite-tcl`. A separate build of the
pinned amalgamation supplies the binding control.

```sh
export SQL_BUILD_DIR=/build
bash ci/sql.sh dev-tcl
bash ci/sql.sh dev-tcl index.test
bash ci/sql.sh adapter-model-tcl insert.test unique.test
```

The first command runs `insert.test` and `unique.test`. The second
deliberately returns a failing status on the surveyed build. The third
also verifies the frontend patch series. Each invocation creates a
fresh run directory with `sqlite-tcl/manifest.json` and a log per file
and provider. The manifest records which names ran, including the last
unfinished assertion, file status, elapsed time, exit code and hashes.

A separate run with patch verification repeated 471 passing assertions
in 12 of the 15 passing files. Five runner unit tests also passed.

Run both survey selections independently. Both commands retain failures
and exit nonzero. The default per-process timeout is 180 seconds.

```sh
bash ci/sql.sh dev-tcl --timeout 240 --jobs 4 \
  table.test alterdropcol.test delete.test index.test alterdropcol2.test \
  insert.test unique.test alterlegacy.test alter.test alter4.test \
  altertrig.test index2.test index3.test index4.test indexedby.test \
  insert2.test select1.test update.test
bash ci/sql.sh dev-tcl --timeout 90 --jobs 3 \
  coalesce.test orderby3.test alias.test insert5.test orderby2.test \
  affinity3.test createtab.test between.test affinity2.test default.test \
  substr.test select2.test insert3.test quote.test aggorderby.test \
  upsert2.test count.test null.test upsert1.test select3.test \
  distinct2.test collate1.test aggnested.test check.test cast.test \
  distinct.test returning1.test orderby1.test insert4.test view.test \
  trigger1.test conflict.test
```

## What executes

Each file runs in three fresh processes and working directories. Root
builds run the test processes as UID and GID 65534 so read-only tests
exercise ordinary filesystem permissions.

1. SQLite's stock `testfixture` runs the original file with its original
   `tester.tcl`. Tcl execution traces record assertion boundaries.
2. A standalone Tcl shell runs the same file with SQLite's public
   `tclsqlite.c` linked to the pinned SQLite shared library.
3. The same Tcl binding links to `libc_fixture_model.so` and opens
   registered Mako catalogs. Reopens share a catalog until Tcl deletes
   the path. Separate private opens receive fresh catalogs.

The two standalone runs load the stock capability array, test helpers
and comparison code. The driver omits fixture-specific startup and
shutdown operations for allocators, VFS checks and test extensions.
The files and expected results stay unchanged. Unavailable binding APIs
stop the process. Physical file edits, multi-process sharing and automatic
registration of paths used only by SQL ATTACH are outside this model.
A model failure can come from these boundaries, the binding, SQL or
storage. Reproduce it separately before assigning a cause.
