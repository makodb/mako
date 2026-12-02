# C function argument-count overloads

SQLite keeps separate registrations for each function name and argument count.
An exact argument count takes precedence over a variadic registration. Removing
an exact registration leaves that argument count unavailable, even if a variadic
callback remains registered under the same name.

The original comparison assumed removal would fall back to the variadic
callback. Pinned SQLite 3.50.4 disproved those two expectations. The corrected
46-observation comparison passes on SQLite and finds 18 differences in Turso's
preceding frontend. The original and corrected evidence remain available.

Patch 0065 keys Turso's external function registry by normalized name and argument
count. A deleted registration retains an empty entry, which prevents variadic
fallback. Native functions with several supported argument counts share their
existing owner across those entries. The extension API's name-only removal
still removes all argument counts; the C API removes only its requested count.
No extension ABI struct changes.

C callback ownership uses the same name/count key. Adding another overload
preserves existing user data. Replacement or removal checks whether that exact
registration has a callback before refusing changes during an active statement.
An active statement can therefore coexist with registration of a new argument
count, as SQLite permits. Rejected replacement destroys only the new data.

The frontend tree is `43fe99bfa1763fd418c35ed9ed9f45be06fea026`.
The unchanged original C executable passes all 46 corrected observations.
The shared consumer version and the preceding 108 observations match SQLite.
Default C 11, provider one and Mako ownership four cases pass, together with
strict Mako C binding Clippy and C11 consumer syntax checks. Core passes 1,874
tests with nine existing ignores. All 44 native extension, 49 statement
lifecycle and 175 logical-storage model cases pass. The unchanged randomized C
oracle also passes 64 scenarios against pinned SQLite with seed `0xDEC0DE`.

The first qualification driver selected a nested one-test summary instead of
the core suite's final result. The continuation checked the same 990 source
hashes, reused the completed checks and ran only the remaining suites. It did
not rerun passing cases or change their expectations.

Evidence in `/build/logs`:

- `sql-capi-function-overloads-baseline-01.json` records the two incorrect
  expectations and both original executions.
- `sql-capi-function-overloads-baseline-02.json` records the corrected 46
  observations and Turso's 18 differences.
- `sql-capi-overloads-candidate-01.json` preserves the unchanged C executable
  passing against the first corrected library.
- `sql-capi-overloads-inputs-01.json` records the 990 frozen source inputs for
  final qualification. The rebuilt library excludes incidental formatting
  changes from the first candidate.
- `sql-capi-overloads-driver-failed-01.json` preserves the summary parser error.
  `sql-capi-overloads-inputs-02.json` and
  `sql-capi-overloads-qualified-02.json` record the unchanged-source continuation
  and completed checks.
- `sql-capi-pinned-oracle-qualified-05.json` records the randomized comparison.

The native Mako consumer covers 154 observations. Builtin function overrides,
text-encoding preferences,
function flags, aggregate/window callbacks, terminal-error restart behavior and
the remaining SQLite C API inventory are still open.

Native qualification subsequently passes on both Mako engines. Each engine passes
all six fresh-process cases, the production C consumer with 154 exact pinned
SQLite observations, four Mako ownership tests, strict Clippy, the production
dependency check and C/C++ header checks. The source inputs and executable/library
archives are recorded in `sql-capi-overloads-native-qualified-01.json`.
