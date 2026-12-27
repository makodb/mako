# MongoDB 8.0 core V1

This contract defines what a client can observe in the specified workflows
on MongoDB Community 8.0.38 with libmongoc 2.6.1. V1 names this release.
It does not require setting MongoDB's `apiVersion`. The [release audit](../validation/core-v1/README.md)
verifies the contract against the reference. Mako remains a separate phase.

## Frozen scope

| Area | Required behaviors | Distinct histories within area | Principal clauses |
|---|---:|---:|---:|
| [Connect, read and write](exchange.md) · [IDs](exchange.json) | 51 | 380 | 244 |
| [Document semantics and catalog](semantics.md) · [IDs](semantics.json) | 54 | 403 | 311 |
| [Sessions, transactions and recovery](recovery.md) · [IDs](recovery.json) | 37 | 130 | 134 |

M1 froze 142 obligations across 32 command names. At freeze all 142
awaited a new run. None lacked a planned witness. Of the initial 904
application histories, 898 were available at the previous roadmap
revision. Six new ones closed these gaps, in dependency order.

1. `tuple_build` and `driver-tuple_build` test index creation over a
   duplicate compound key, recovery after repair and catalog visibility.
2. `tuple_write` and `driver-tuple_write` test uniqueness across documents
   including multikey values and observable writes after item errors.
3. `standalone-transaction-numbers` requires the two transaction number
   rejections and reads back the collection after each.
4. `driver-txn_lost_commit` tests two clients, visibility before commit,
   a successful but withheld commit reply, retry and final visibility.

The first run covered 677 primary clauses and 6,507 application steps.
[Revision two](semantics.md#selection-history) adds five histories and
two primary clauses while retaining all 142 behaviors. The release
[register](register.json) fixes 679 primary clauses and 6,543 application
steps in 909 histories. Three setup histories run ten times for a total
of 919 histories and 6,637 positions.
Count a shared history once and each scheduled copy of setup separately.

| Deployment | Histories with setup | Setup copies | Positions | C calls |
|---|---:|---:|---:|---:|
| Standalone | 761 | 0 | 4,881 | 2,287 |
| Standalone with TLS and authorization | 3 | 0 | 38 | 37 |
| Standalone SCRAM fixtures | 22 | 0 | 22 | 22 |
| One writable replica member | 102 | 1 | 1,373 | 819 |
| One member with frequent session synchronization | 16 | 8 | 162 | 0 |
| One member with controlled faults | 15 | 1 | 161 | 135 |

## Reading the register

For a behavior, start in its area file. Each principal rule must have a
primary witness in the named histories. Follow `requiredProfiles` and
`selection[history]` for the exact deployment and ordered steps. Positions
start at one. Each step requires all its `require` predicates. Follow their
IDs into [rules.json](../rules.json) for source spans and obligations.
The [executable history](../interface.md) supplies request values and types,
preconditions, order, bindings, state changes, and reply predicates. Every
named history runs in full, including its supporting assertions. No
cross-product of profiles, options or BSON inputs is implied.

For example, begin with `exchange.continuation` and
`exchange.cancellation`. A live first batch must bind a cursor. The
continuation uses that binding until exhaustion. The cancellation path
kills its own binding and checks the next attempted fetch. A correct
first batch cannot compensate for a missing final check. The `compare`
entries are separate source predictions on the same observation.
[Decisions](decisions.json) link them to their controlling clauses.
They cannot give credit to a failed primary assertion.

### Classification of source inventories

The following rules define the classification for every indexed row.
The required behavior is the exact scenario and its observable result.
A field supplied on a rejected request carries no general acceptance
claim. An omitted field gets its meaning from the specific default or
control in the history. A reference to an option does not establish
every possible value or side effect.

- `inventory.commands` partitions all 161 [pages](../inventory/commands.jsonl).
  The 32 required names have bounded contracts. Eight additional names
  observe or prepare state only. Three were removed. `filemd5` belongs to
  optional GridFS. The other 117 names fall outside the application tasks
  in the [roadmap](../../../../docs/architecture/mongodb-8-roadmap.md).
- `manualInputs` joins the reviewed manual tables and syntax templates
  by command and input path, with source lines. Of 661 paths, 173 have
  required raw request positions. `collectionOptions` links 29 of 132
  C parser keys at their direct call sites. Empty lists exclude that
  form from the corresponding raw or direct-call promise. Command
  monitoring, implicit driver defaults and helper arguments remain
  mandatory where their enclosing steps specify them.
- `operatorRoles` binds 112 of 320 inventoried roles to selected raw
  requests or required monitored commands. An empty map excludes the
  role. Keys distinguish query, projection, update, pipeline, expression
  and accumulator positions. The channels distinguish a successful raw
  envelope, an item error, a command rejection and a required driver
  command. The application result remains in the same executable step.
- `driverReview` follows the array order within each path in the
  [driver review](../driver-review.json). For each of 1,038 groups, only
  the listed primary-rule intersection is required. 148 groups intersect.
  The remaining requirements concern unselected features, client internals
  or forms outside these workflows. No group receives blanket credit.
- `assertionLinks` binds 125 [published assertion sites](../inventory/assertions.jsonl)
  to selected histories by suite, test index and JSON pointer. The other
  6,178 modeled sites belong to different histories, 2,400 require other
  prerequisites, and two were ignored by their source review. A link
  identifies a check within a selected history. It does not certify a
  whole upstream test suite.

Only the selected forms are required. Other forms within these inventories
fall outside the bounded V1 workflows unless specifically identified as
optional. In particular, GridFS upload, download, stream repair and legacy
file helpers are optional. Ordinary binary documents, unique compound keys
and cursor order have their own core checks. Multi-member failover, sharding,
managed services, encryption helpers, administration and additional drivers
remain separate profiles. See the [roadmap](../../../../docs/architecture/mongodb-8-roadmap.md#what-can-wait)
and the limits in each area for details.

## Reproducing the scope

Use the repository's [container setup](../README.md) with the pinned
source cache. Run these commands from the repository root.

```sh
bash scripts/test_mongodb.sh core-v1 > /tmp/register.json
cmp /tmp/register.json spec/mongodb/8.0/v1/register.json
bash scripts/test_mongodb.sh export --case standalone-transaction-numbers
```

The exporter derives the register from contract inputs alone. The
offline checker rebuilds it before a deployment. A new interpretation
must retain the previous prediction and explain the source change.
Record any changes to selection and counts with a new revision.
