# MongoDB 8.0.38 validation checkpoint

Revision `7d8cd2afcc647802406dd3125ead0b2132ba2538` covers 21,416 histories in 72 selections.
Audit SHA-256 `c514175a2882e31eff088b76cdc3753256c837c9a546ebd025fdc1576849a400`.

## Scope

- Of 158 active commands, 158 have a passing command error,
  158 have a required C event and 154 have a successful reply.
  Clean exit applies to `shutdown`. Commands with neither positive result are `getAuditConfig`, `logApplicationMessage`, `setAuditConfig`.
- Of 460 manual option paths, 455 have a successful reply
  and 3 have a clean exit.
- MongoDB matched 154,588 of 155,542 primary steps. 954 differed
  and 0 had no verdict after an interruption.
- Private libmongoc 2.6.1 programs matched in 4,275 of 4,482 cases.
  91 calls lacked a URI handle. See the private comparison index for release controls.

Each count describes the scheduled inputs on this revision. A successful request
can ignore an option. A passing command example does not establish complete behavior.

## Rule evidence

| Layer | Every site passed | Some passed | None passed |
|---|---:|---:|---:|
| client | 1,765 | 111 | 95 |
| server | 2,911 | 162 | 126 |
| wire | 24 | 3 | 0 |
| Total | 4,700 | 276 | 221 |

A failure can withhold credit from several rules. Competing predictions are
counted separately. These figures cannot estimate a percentage of the entire API.

## First difference per scheduled MongoDB history

| Position | Second prediction matched | Neither matched | No second verdict |
|---|---:|---:|---:|
| First | 390 | 40 | 92 |
| Later | 389 | 18 | 25 |

132 first differences across 43 topics lack a matching second prediction.
Later differences retain their own verdicts. A second match leaves the primary
difference open. The two checks can concern different fields.

## Option controls

Ordinary success and rejection pairs cover 373 paths. Additional paths use
two or more accepted BSON types (56), search forwarding to a scripted
service (16) or a clean exit paired with rejection (2).
Paths in multiple categories are counted separately (0).

The following paths have no passing control in those categories.

- With a successful request or exit — `currentOp.$all`, `currentOp.$ownOps`, `dbHash.collections`, `fsync.fsyncLockAcquisitionTimeoutMillis`, `fsync.lock`, `logRotate.comment`, `replSetReconfig.force`, `validate.checkBSONConformance`, `validate.full`, `validate.metadata`, `validate.repair`
- Without a successful request or exit — `setAuditConfig.auditAuthorizationSuccess`, `setAuditConfig.filter`

## Topics without a matching second prediction on the first difference

| Topic | Neither matched | No second verdict |
|---|---:|---:|
| Isolated R40 intervals | 12 | 0 |
| Preferred bucket boundaries | 12 | 0 |
| Binary diagnostic options | 0 | 10 |
| Backup and operation inventory option types | 0 | 8 |
| Change stream deadlines | 0 | 6 |
| Session cleanup deadline and abort suppression | 6 | 0 |
| Percentiles at nonpositive maxima | 0 | 5 |
| Backup timeout type | 0 | 4 |
| Consecutive preferred bucket intervals | 0 | 4 |
| Deadline without a selectable server | 0 | 4 |
| Existing first row in a densified partition | 0 | 4 |
| Preferred intervals at two decimal scales | 4 | 0 |
| Removable sum type | 4 | 0 |
| Rotation comment in the log | 0 | 4 |
| GridFS lifetime across idle time | 0 | 3 |
| Abort deadline after callback timeout | 0 | 2 |
| Binary delete limit and subsequent state | 0 | 2 |
| Connection handshake timing | 0 | 2 |
| Cursor checkout behind the load balancer | 0 | 2 |
| Cursor operation spans | 0 | 2 |
| Draining a shard with the balancer paused | 0 | 2 |
| Human OIDC options in connection strings | 0 | 2 |
| Local sampling plans | 0 | 2 |
| Reconfiguration with binary force | 0 | 2 |
| Repeated time zone | 2 | 0 |
| Sampling plan | 0 | 2 |
| Stepdown with binary force | 0 | 2 |
| Trace exception types | 0 | 2 |
| Tracing and query text settings | 0 | 2 |
| Authentication error on checkout | 0 | 1 |
| Background authentication deadlines | 0 | 1 |
| Binary rotation comment | 0 | 1 |
| DBRef database field present with null | 0 | 1 |
| Driver helper cloud precedence | 0 | 1 |
| Fractional sample size | 0 | 1 |
| Generic cursor command read preference | 0 | 1 |
| Hashed key selection | 0 | 1 |
| Load-balanced service generation | 0 | 1 |
| Prepared transaction and backup deadline | 0 | 1 |
| Prepared transaction and syntax deadline | 0 | 1 |
| Query statistics privileges | 0 | 1 |
| Single-value deviation on the classic engine | 0 | 1 |
| Strict API admission of movePrimary | 0 | 1 |
