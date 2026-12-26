# Changes in reference comparisons

| Revision | Histories | Audit SHA-256 |
|---|---:|---|
| `debb88f6ab` | 23,269 | `25569819196cb7ca9dfdb8bd696c93a33457a1de2866d95f12820238d54ab281` |
| `b1e42006ed` | 23,542 | `1431dfb41610e9c2669143dfeac92a843bd8f4d1514f0690762aeb88236e4d2b` |

The manifests have 23,251 names with identical hashes, 18 with changed hashes,
273 added and 0 removed. The server and router digests and libmongoc
release agree. The harness, scheduling and live state may differ.
Changed executable digests include `dnsAdapterSHA256`.

## Where the differences occurred

A location is a suite and history name, plus the step number for MongoDB.
A private C program counts once. A repeat means the same location on an
identical history failed both times. Its cause or observed value may differ.
A missing failure does not establish that the location passed. For example,
a history can move between suites. Withheld positions get no passing credit.

| Failure location | Earlier steps | Later steps | Earlier C programs | Later C programs |
|---|---:|---:|---:|---:|
| Same history and position | 1,016 | 1,016 | 246 | 246 |
| Same history, only one audit reports the difference | 2 | 3 | 0 | 0 |
| Same history, no verdict on the other run | 0 | 0 | 0 | 0 |
| Edited history | 12 | 11 | 0 | 0 |
| Removed or added history | 0 | 43 | 0 | 0 |
| Total | 1,030 | 1,073 | 246 | 246 |

## Topics on identical histories with a failure in just one audit

These counts include differences opposite a withheld position. The table
above counts such cases separately.

| Topic | Earlier steps only | Later steps only | Earlier C only | Later C only |
|---|---:|---:|---:|---:|
| Lookup commit decision and participant total | 0 | 1 | 0 | 0 |
| Lookup participant counters | 0 | 1 | 0 | 0 |
| Minimum wait for a blocked command | 1 | 0 | 0 | 0 |
| Router recovery counters | 1 | 0 | 0 | 0 |
| Selection of the primary as a sync source | 0 | 1 | 0 | 0 |
