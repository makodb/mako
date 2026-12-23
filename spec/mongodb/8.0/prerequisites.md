# Prerequisite contracts

The [rules](prerequisites.json) and
[programs](mongo80/audit_enabled.py) describe interfaces with required
conditions the current validation environment cannot provide. Their
[trace predicate](mongo80/prerequisite.py) checks each action, source
and observation in order. A missing operation, a missing prerequisite
or a substituted request invalidates the trace. Supplying synthetic
observations can test the predicate itself. Only a deployment that
actually meets the conditions can supply validation evidence.

These programs do not appear in the scheduled history manifest. The
offline check independently verifies a SHA-256 digest of their
[export](prerequisites.sha256). The export includes the initial
evidence, commands, transitions, typed result predicates and source
references. Both manifests contribute to the overall specification
digest. A change to a shared wire rule requires reviewing both.

```sh
scripts/mongodb_container.sh bash scripts/test_mongodb.sh export --prerequisites >prerequisites.jsonl
sha256sum -c spec/mongodb/8.0/prerequisites.sha256
scripts/mongodb_container.sh bash scripts/test_mongodb.sh coverage --command getAuditConfig
```

The `prerequisites` list on each applicable command names the programs,
rule IDs and one-based positions. The generated positive and negative
cases have no effect on the counts of live checks, strict API
admission or concern coverage.

## Enterprise auditing

These five programs require an authorized, isolated MongoDB Enterprise
8.0 deployment with file auditing. No Enterprise deployment was used
in the Community audit. The Community program `audit_community` checks
the unextended build and command catalog. `audit_disabled` tests
rejection when the feature is unavailable. A missing command cannot
establish an authorization decision. None of these results establishes
that an enabled audit log works.

| Program | Required observations |
|---|---|
| `enterprise_static` | Read the configured filter and authorization flag from a member outside distributed management. |
| `enterprise_runtime` | Check the registered commands. Change and reread the filter. Verify strict v1 and write concern rejections preserve it. Check event order, exclusion and persistence after a clean restart. |
| `enterprise_role` | Verify the configured administrator and both test principals. Require rejection for the user administrator and a recorded application message for the cluster administrator. |
| `enterprise_conflict_static_filter` | Start a clean control and reject runtime management combined with a static filter. |
| `enterprise_conflict_static_success` | Start a clean control and reject runtime management with an explicitly configured authorization flag, even when false. |

Use the `mongo` schema and a fresh, private JSON audit file for each
program. Run the runtime operations on one connection to the writable
primary. For the role program the event window uses the cluster
administrator's connection. Retain every matching record in file order
from opening the connection through the final expected marker.
Match the action and marker first, before examining the result code.
The projection includes the filtered message so that an unexpected
record fails the predicate. A later collection drop establishes a
flush boundary for the preceding message on the same connection.
An empty file or elapsed wait cannot establish exclusion.

The runtime readback is local to the primary. It does not assert
synchronous propagation to polling routers. The example generation
field is type-checked if returned. The error phase of an unsupported
write concern is a prediction derived from the cited command tests.
The fixture contract covers neither the OCSF event schema nor a hosted
audit service. Preserve these limits when adding a live adapter.
## Failed resharding with retained metadata

The [retained metadata program](mongo80/retained_reshard.py) requires
a failed redistribution with a primary change before completion.
Collect the original source identity and rows, both writable primary
addresses and evidence that the operation has failed and recovery is
no longer active. Test controls must be off. A fixture that writes to
the catalog does not satisfy this condition.

The program requires a specific remaining abort record, bound to
the same source UUID, namespace and operation ID as the collection.
The temporary namespace from that record becomes the key of a later
catalog read. A success reply alone is insufficient. Verify removal
of the old fields, the active coordinator and the temporary collection
entry. Read the application rows again under the original shard key.
This is one sufficient precondition inferred from the release schema
and cleanup tests. It does not require every failure to leave this
kind of residue.

In the separately executed `reshard-recovery` case, the metadata was
already gone before the manual request. Its successful command and
preserved data give no evidence of removal by the manual request.
