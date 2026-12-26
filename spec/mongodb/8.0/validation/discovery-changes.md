# Changes in reference comparisons

| Revision | Histories | Audit SHA-256 |
|---|---:|---|
| `6699c1660c` | 19,578 | `698d72ceaa61bf152d3799b3b392794786802767496f11ed534a408be3c5df47` |
| `7d8cd2afcc` | 21,416 | `c514175a2882e31eff088b76cdc3753256c837c9a546ebd025fdc1576849a400` |

The manifests have 19,523 names with identical hashes, 55 with changed hashes,
1,838 added and 0 removed. The server and router digests and libmongoc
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
| Same history and position | 899 | 899 | 61 | 61 |
| Same history, only one audit reports the difference | 8 | 0 | 0 | 0 |
| Same history, no verdict on the other run | 0 | 0 | 0 | 0 |
| Edited history | 13 | 13 | 0 | 0 |
| Removed or added history | 0 | 42 | 0 | 146 |
| Total | 920 | 954 | 61 | 207 |

## Topics on identical histories with a failure in just one audit

These counts include differences opposite a withheld position. The table
above counts such cases separately.

| Topic | Earlier steps only | Later steps only | Earlier C only | Later C only |
|---|---:|---:|---:|---:|
| Local key vault deadlines | 2 | 0 | 0 | 0 |
| Lock request metadata at a router | 1 | 0 | 0 | 0 |
| Lookup participant counters | 1 | 0 | 0 | 0 |
| Primary source with chaining disabled | 1 | 0 | 0 | 0 |
| Range cleanup on the original shard | 1 | 0 | 0 | 0 |
| Router recovery counters | 2 | 0 | 0 | 0 |
