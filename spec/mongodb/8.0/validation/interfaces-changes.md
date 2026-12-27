# Changes in reference comparisons

| Revision | Histories | Audit SHA-256 |
|---|---:|---|
| `076f0d98e9` | 22,251 | `8b8adadc304cd74d6df9b7b8f0bc2d01519ecc3c48ebaa558cc39b0174fa020f` |
| `debb88f6ab` | 23,269 | `25569819196cb7ca9dfdb8bd696c93a33457a1de2866d95f12820238d54ab281` |

The manifests have 21,941 names with identical hashes, 310 with changed hashes,
1,018 added and 0 removed. The server and router digests and libmongoc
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
| Same history and position | 962 | 962 | 209 | 209 |
| Same history, only one audit reports the difference | 2 | 3 | 0 | 0 |
| Same history, no verdict on the other run | 0 | 0 | 0 | 0 |
| Edited history | 0 | 0 | 0 | 0 |
| Removed or added history | 0 | 65 | 0 | 37 |
| Total | 964 | 1,030 | 209 | 246 |

## Topics on identical histories with a failure in just one audit

These counts include differences opposite a withheld position. The table
above counts such cases separately.

| Topic | Earlier steps only | Later steps only | Earlier C only | Later C only |
|---|---:|---:|---:|---:|
| First attempt to change background compaction | 1 | 0 | 0 | 0 |
| Minimum wait for a blocked command | 0 | 1 | 0 | 0 |
| Primary source with chaining disabled | 1 | 0 | 0 | 0 |
| Range cleanup on the original shard | 0 | 1 | 0 | 0 |
| Router recovery counters | 0 | 1 | 0 | 0 |
