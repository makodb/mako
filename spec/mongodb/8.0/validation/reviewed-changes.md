# Changes in reference comparisons

| Revision | Histories | Audit SHA-256 |
|---|---:|---|
| `b1e42006ed` | 23,542 | `1431dfb41610e9c2669143dfeac92a843bd8f4d1514f0690762aeb88236e4d2b` |
| `fa08d58a93` | 23,734 | `c8db1616f69d91884d01cf859ce97e9bd29b6f31c66e8c0808e85625f77220f6` |

The manifests have 23,541 names with identical hashes, 1 with changed hashes,
192 added and 0 removed. The server and router digests and libmongoc
release agree. The harness, scheduling and live state may differ.
Changed executable digests include `dnsAdapterSHA256`, `driverSHA256`, `vaultDriverSHA256`.

## Where the differences occurred

A location is a suite and history name, plus the step number for MongoDB.
A private C program counts once. A repeat means the same location on an
identical history failed both times. Its cause or observed value may differ.
A missing failure does not establish that the location passed. For example,
a history can move between suites. Withheld positions get no passing credit.

| Failure location | Earlier steps | Later steps | Earlier C programs | Later C programs |
|---|---:|---:|---:|---:|
| Same history and position | 1,070 | 1,070 | 246 | 246 |
| Same history, only one audit reports the difference | 3 | 2 | 0 | 0 |
| Same history, no verdict on the other run | 0 | 0 | 0 | 0 |
| Edited history | 0 | 0 | 0 | 0 |
| Removed or added history | 0 | 10 | 0 | 0 |
| Total | 1,073 | 1,082 | 246 | 246 |

## Topics on identical histories with a failure in just one audit

These counts include differences opposite a withheld position. The table
above counts such cases separately.

| Topic | Earlier steps only | Later steps only | Earlier C only | Later C only |
|---|---:|---:|---:|---:|
| Lookup commit decision and participant total | 1 | 0 | 0 | 0 |
| Lookup participant counters | 1 | 1 | 0 | 0 |
| Proxy client configuration and hello | 0 | 1 | 0 | 0 |
| Selection of the primary as a sync source | 1 | 0 | 0 | 0 |
