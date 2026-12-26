# Unified test environment coverage

The [case inventory](inventory/unified.jsonl) records 1,629 tests from
435 files in libmongoc 2.6.1. The [environment model](mongo80/unified_environment.py)
checks the Serverless and client-side field level encryption (CSFLE)
conditions at file and test scope. Each scope needs at least one
alternative that passes as a whole. The two scopes must both pass.
Other constraints remain in the [version and topology projection](../../../tests/mongodb/contract/unified.py).

A **linked case** has a corresponding executable history here.
**Modeled**, **gated** and **ignored** count assertion sites. See the
[reference audit](validation/README.md#latest-full-audit) for outcomes.
Counts use the original case once, even when several constraints apply.
The last two columns count cases and can overlap. The
[C runner exclusions](inventory/runner_skips.jsonl) are separate from
the test authors' `skipReason` and do not remove a local history.

| Environment | Cases | Linked | Modeled | Gated | Ignored | Exclude Serverless | C exclusions |
|---|---:|---:|---:|---:|---:|---:|---:|
| Authentication enabled | 59 | 59 | 745 | 0 | 0 | 17 | 11 |
| Authentication mechanism | 6 | 6 | 33 | 0 | 0 | 6 | 0 |
| CSFLE gated | 375 | 0 | 0 | 1,616 | 0 | 3 | 0 |
| CSFLE local controls | 39 | 39 | 147 | 0 | 0 | 1 | 0 |
| Load balanced | 39 | 39 | 512 | 0 | 1 | 6 | 4 |
| Load balanced with authentication | 1 | 1 | 7 | 0 | 0 | 0 | 0 |
| Server parameters | 4 | 4 | 12 | 0 | 0 | 3 | 0 |
| candidate | 910 | 910 | 4,847 | 0 | 1 | 222 | 81 |
| other-version | 188 | 0 | 0 | 731 | 0 | 26 | 2 |
| skip | 8 | 0 | 0 | 53 | 0 | 2 | 0 |
| Total | 1,629 | 1,058 | 6,303 | 2,400 | 2 | 286 | 98 |

| Declared dependencies of gated CSFLE controls | Cases | Gated sites |
|---|---:|---:|
| Analysis | 234 | 1,004 |
| Analysis and AWS options | 10 | 144 |
| Analysis and provider | 93 | 344 |
| Neither listed | 6 | 11 |
| Provider | 32 | 113 |

## Serverless scope

The [obsolescence notice](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/serverless-testing/README.md#L3-L11)
retires the provisioning, suite selection, analyzer matching, routing
and cleanup instructions in the historical Atlas Serverless test plan.
The [unified format](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#L335-L348)
allows a runner without Serverless support to skip cases requiring it.
The [C runner](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/tests/unified/runner.c#L775-L778)
ignores the flag. The model checks it explicitly. All 1,629 cases admit a
non-Serverless environment on this dimension, and 286 exclude Serverless.
No hosted execution is claimed. [Atlas SFP](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/atlas-sfp-testing/atlas-sfp-testing.md#L1-L12)
has separate requirements.

## Client-side encryption scope

The [unified format](https://github.com/mongodb/specifications/blob/49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d/source/unified-test-format/unified-test-format.md#L375-L389)
requires server 4.2 or newer, libmongocrypt, and either `crypt_shared`
or `mongocryptd` when CSFLE is required. The local profile has
Community 8.0.38 and libmongocrypt 1.21.3. It has neither analyzer.
The [C runner](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/tests/unified/runner.c#L811-L867)
also checks [test environment variables](https://github.com/mongodb/mongo-c-driver/blob/2.6.1/src/libmongoc/tests/test-libmongoc.c#L2517-L2546).
This report never reads those values.

Among cases in range without an explicit skip, **414** require CSFLE.
For 39 of them, the local programs exercise 147 modeled assertions
using explicit operations or bypass modes. Their results describe
local behavior. They cannot establish that the original test ran
under its required environment.

The other 375 have separate [controls](inventory/conditional.jsonl)
and 1,616 gated assertion sites. The dependency table groups those
controls by the recorded need for automatic analysis and a named
service family (AWS, Azure, GCP or KMIP). Ten catalog controls
specify AWS options separately. The six cases with neither requirement
listed cover two compactions, three constructor examples and one
invalid master key. The original CSFLE condition still applies to all
six. A successful control earns no site credit for the gated case.

## Reproduction

Run from the repository root. The [reader](../../../tests/mongodb/contract/unified_environment_report.py)
uses only the checked-in indexes.

```sh
PYTHONPATH=spec/mongodb/8.0 python3 -B tests/mongodb/contract/unified_environment_report.py
```
