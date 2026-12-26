# Changes in reference comparisons

| Revision | Histories | Audit SHA-256 |
|---|---:|---|
| `7d8cd2afcc` | 21,416 | `c514175a2882e31eff088b76cdc3753256c837c9a546ebd025fdc1576849a400` |
| `076f0d98e9` | 22,251 | `8b8adadc304cd74d6df9b7b8f0bc2d01519ecc3c48ebaa558cc39b0174fa020f` |

The manifests have 19,802 names with identical hashes, 1,614 with changed hashes,
835 added and 0 removed. The server and router digests and libmongoc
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
| Same history and position | 914 | 914 | 204 | 204 |
| Same history, only one audit reports the difference | 0 | 2 | 0 | 0 |
| Same history, no verdict on the other run | 0 | 0 | 0 | 0 |
| Edited history | 40 | 40 | 3 | 3 |
| Removed or added history | 0 | 8 | 0 | 2 |
| Total | 954 | 964 | 207 | 209 |

## Topics on identical histories with a failure in just one audit

These counts include differences opposite a withheld position. The table
above counts such cases separately.

| Topic | Earlier steps only | Later steps only | Earlier C only | Later C only |
|---|---:|---:|---:|---:|
| First attempt to change background compaction | 0 | 1 | 0 | 0 |
| Primary source with chaining disabled | 0 | 1 | 0 | 0 |
