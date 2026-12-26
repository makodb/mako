# MongoDB 8.0.38 validation checkpoint

Revision `fa08d58a93218d309d58ebb32e6ad60bb7db3d1c` covers 23,734 histories in 80 selections.
Audit SHA-256 `c8db1616f69d91884d01cf859ce97e9bd29b6f31c66e8c0808e85625f77220f6`.

## Scope

- Of 158 active commands, 158 have a passing command error,
  158 have a required C event and 154 have a successful reply.
  Clean exit applies to `shutdown`. Commands with neither positive result are `getAuditConfig`, `logApplicationMessage`, `setAuditConfig`.
- Of 460 manual option paths, 455 have a successful reply
  and 3 have a clean exit.
- MongoDB matched 165,295 of 166,377 primary steps. 1,082 differed
  and 0 had no verdict after an interruption.
- Private libmongoc 2.6.1 programs matched in 4,704 of 4,950 cases.
  91 calls lacked a URI handle. See the private comparison index for release controls.

Each count describes the scheduled inputs on this revision. A successful request
can ignore an option. A passing command example does not establish complete behavior.

## Rule evidence

| Layer | Every site passed | Some passed | None passed |
|---|---:|---:|---:|
| client | 2,309 | 120 | 174 |
| server | 2,976 | 165 | 134 |
| wire | 24 | 3 | 0 |
| Total | 5,309 | 288 | 308 |

A failure can withhold credit from several rules. Competing predictions are
counted separately. These figures cannot estimate a percentage of the entire API.

## First difference per scheduled MongoDB history

| Position | Second prediction matched | Neither matched | No second verdict |
|---|---:|---:|---:|
| First | 502 | 40 | 104 |
| Later | 398 | 18 | 20 |

144 first differences across 49 topics lack a matching second prediction.
Later differences retain their own verdicts. A second match leaves the primary
difference open. The two checks can concern different fields.

## Option controls

Ordinary success and rejection pairs cover 380 paths. Additional paths use
two or more accepted BSON types (56), search forwarding to a scripted
service (16) or a clean exit paired with rejection (2).
Paths in multiple categories are counted separately (0).

The following paths have no passing control in those categories.

- With a successful request or exit — `currentOp.$all`, `currentOp.$ownOps`, `fsync.fsyncLockAcquisitionTimeoutMillis`, `logRotate.comment`
- Without a successful request or exit — `setAuditConfig.auditAuthorizationSuccess`, `setAuditConfig.filter`

## Topics without a matching second prediction on the first difference

| Topic | Neither matched | No second verdict |
|---|---:|---:|
| Isolated R40 intervals | 12 | 0 |
| Preferred bucket boundaries | 12 | 0 |
| Traced cursor iteration | 0 | 8 |
| Change stream deadlines | 0 | 6 |
| Session cleanup deadline and abort suppression | 6 | 0 |
| Percentiles at nonpositive maxima | 0 | 5 |
| Trace error placement and redaction | 0 | 5 |
| Consecutive preferred bucket intervals | 0 | 4 |
| Deadline without a selectable server | 0 | 4 |
| Existing first row in a densified partition | 0 | 4 |
| Find trace configuration and span fields | 0 | 4 |
| Preferred intervals at two decimal scales | 4 | 0 |
| Removable sum type | 4 | 0 |
| Rotation comment in the log | 0 | 4 |
| Structured connection logs | 0 | 4 |
| GridFS lifetime across idle time | 0 | 3 |
| Human OIDC options in connection strings | 0 | 3 |
| Operation timeout inheritance | 0 | 3 |
| Prepared transaction and default acquisition interval | 0 | 3 |
| Transaction session defaults and callback budgets | 0 | 3 |
| Abort deadline after callback timeout | 0 | 2 |
| Connection handshake timing | 0 | 2 |
| Cursor checkout behind the load balancer | 0 | 2 |
| Cursor operation spans | 0 | 2 |
| Draining a shard with the balancer paused | 0 | 2 |
| Local sampling plans | 0 | 2 |
| Pool establishment and shutdown | 0 | 2 |
| Reconfiguration with binary force | 0 | 2 |
| Repeated time zone | 2 | 0 |
| Sampling plan | 0 | 2 |
| Socket deadlines and partial replies | 0 | 2 |
| Stepdown with binary force | 0 | 2 |
| Trace exception types | 0 | 2 |
| Tracing and query text settings | 0 | 2 |
| Authentication error on checkout | 0 | 1 |
| Background authentication deadlines | 0 | 1 |
| Built-in OIDC providers with in-memory responses | 0 | 1 |
| DBRef database field present with null | 0 | 1 |
| Driver helper cloud precedence | 0 | 1 |
| Fractional sample size | 0 | 1 |
| Generic cursor command read preference | 0 | 1 |
| Hashed key selection | 0 | 1 |
| Load-balanced service generation | 0 | 1 |
| Lookup participant counters | 0 | 1 |
| Prepared transaction and backup deadline | 0 | 1 |
| Prepared transaction and syntax deadline | 0 | 1 |
| Proxy client configuration and hello | 0 | 1 |
| Query statistics privileges | 0 | 1 |
| Single-value deviation on the classic engine | 0 | 1 |
