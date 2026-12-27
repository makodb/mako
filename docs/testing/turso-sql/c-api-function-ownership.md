# Scalar C callback ownership

Registering a SQL function on one SQLite connection must not change the callback
or user data registered on another connection. The caller's destructor belongs
to that registration and must run exactly once when its owner is released.

The preceding C binding kept 32 process-wide callback slots and reused slots by
function name alone. A C comparison with pinned SQLite 3.50.4 found 15 failures
across 25 observations. Registering the same name on a second connection changed
the first connection's result from 11 to 22 and destroyed its data prematurely.
Closing handles and finalizing the last zombie statement leaked other callback
owners. Replacement during an active statement changed its next result. Removal
returned success but left the function callable. Only 28 of 40 subsequent
registrations fit in the remaining global slots.

Patch 0063 uses Turso's existing per-registration context and destructor
contract. Each callback owns its C user data, function pointer and connection
identity. Core's shared context owner retains it through prepared programs.
There is no process-wide callback table or fixed bridge-function limit.
The C binding refuses replacement or removal while an existing function's
connection has an active statement. Rejected registrations release their new
data without destroying the original callback. Removal calls the core's
unregister operation. Unsupported aggregate callback shapes return an error.

The patched frontend tree is `fc6b0ac682aecf04470312b873d8266e60c81bfa`.
The exact original C executable now passes all 25 observations. The shared
production-consumer version passes the same observations, alongside the three
failed-open, 28 statement lifecycle, nine busy-write cleanup and ten scalar ABI
observations. Default C 11, provider one and Mako ownership four cases pass,
as do strict Mako C binding Clippy and C11 consumer syntax checks.
The unchanged randomized C oracle also passes 64 scenarios against pinned
SQLite 3.50.4 with seed `0xDEC0DE`.

The first Mako check stopped during Cargo manifest loading because the new
worktree did not initialize the Lion gitlink. It ran no Mako tests. Initializing
the exact committed revision `3496113ab87175b5c10513419979d40b8d2b1916` from local
objects resolved that setup issue. The continuation verified all 986 source
hashes and reused the completed C/default/provider results before running the
remaining Mako and quality checks.

Evidence in the build volume:

- `sql-capi-function-ownership-baseline-01.json` preserves both original C runs,
  their libraries and the 15 differences.
- `sql-capi-function-owner-candidate-01.json` records the original executable
  passing against the new shared library.
- `sql-capi-function-owner-inputs-01.json` records the 986 fixed source inputs.
- `sql-capi-function-owner-build-failed-01.json` retains the missing-manifest
  failure and completed subgates. `sql-capi-function-worktree-dependency-01.json`
  records initialization of the pinned dependency.
- `sql-capi-function-owner-qualified-02.json` records all completed checks and
  exact artifact archives.
- `sql-capi-pinned-oracle-qualified-03.json` records the 64 randomized scenarios.

The shared C consumer includes all 75 observations. It passes through the actual
production Mako shared library on both engines, matching the pinned SQLite
reference exactly. Each engine passes all six fresh-process cases, including
unknown-commit identity and recovery, deferred-close lifetimes, readonly handles
and catalog ownership. Four Mako ownership tests, strict Clippy, the production
dependency check and C/C++ header checks also pass. The source is frozen at
`d6bf589b4da0761e2266e296d4863b2ed75d2dbd`, with 986 inputs. Evidence and exact
binary/library archives are recorded in `sql-capi-combined-native-qualified-02.json`.

Later replacement, arity and terminal-step fixes are separate candidates.
Function flags, builtin overrides, aggregate/window callbacks and the complete
SQLite C API remain open. This checkpoint qualifies the listed callback and
Mako ownership cases; it does not establish full user-defined-function compatibility.
