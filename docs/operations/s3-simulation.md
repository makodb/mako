# Operating simulated S3 storage for a shard

This is an offline development exercise on Linux. Use a private Moto instance,
a trusted local filesystem and one controller per replica. All commands below
use binaries built with `s3-sim`. [Build and test instructions](../testing/s3-simulation/README.md)
include a disposable automated rehearsal.

**Keep the journal, its published checkpoint and the recovery identity.** A
bucket alone cannot restore acknowledged writes. A checkpoint can cover
pre-existing rows which never appeared in the log. A healthy source is
needed for first enrollment. Never promote an unenrolled remote directory.

## Prepare the simulator

Start Moto on IPv4 loopback. Use an empty throwaway bucket. The port is part
of the stored location. Moto's in-memory state goes away when the server exits.

```sh
export AWS_EC2_METADATA_DISABLED=true
export LD_LIBRARY_PATH="$AWS_SDK_ROOT/lib:${LD_LIBRARY_PATH:-}"
export PATH="${CARGO_TARGET_DIR:-$PWD/crates/target}/debug:$PATH"
moto_server -H 127.0.0.1 -p 5000
```

In another shell with the same environment, create the bucket once.

```sh
python3 - <<'PY'
import boto3
from botocore.config import Config
client = boto3.client("s3", endpoint_url="http://127.0.0.1:5000",
    aws_access_key_id="simulation", aws_secret_access_key="simulation",
    region_name="us-east-1", config=Config(proxies={}, s3={"addressing_style": "path"}))
client.create_bucket(Bucket="mako-sim")
PY
scope=5000/mako-sim/rehearsal
```

The node accepts only `PORT/BUCKET/PREFIX`. It supplies dummy credentials,
uses path-style HTTP on 127.0.0.1 and disables redirects, system proxy lookup
and SDK retries. Only conditional range reads retry 429 or 503, at most twice.
Keep the server, port, bucket and namespace private. Local locks cannot fence
a different machine, copied controller or an independent low-level opener.

## Repair an embedded database group

Use the Rust API for a grouped root. The standalone recovery CLI expects
one application per journal. For the initial open, give the trusted host
an empty, private root and one `ApplicationOptions` per logical database.
This example uses a loopback bucket already provisioned as above.

```rust
use mako_rocksdb::{ApplicationOptions, DatabaseGroup, GroupOptions, Simulator, StoragePlacement};

let mut node = GroupOptions::new("/var/lib/mako/example-group");
node.create = true;
let local = ApplicationOptions::new(11);
let mut tiered = ApplicationOptions::new(22);
let scope = Simulator::new(5000, "mako-sim", "example-group")?;
tiered.placement = StoragePlacement::Simulation(scope);
let apps = vec![local, tiered];
let group = DatabaseGroup::open(node.clone(), apps.clone())?;
node.create = false;
```

The example uses a local journal. The operator can set `node.journal`
to a simulated placement before bootstrap. To replicate, provide the
same Raft group, peer directory and logical catalog on each node with a
different local root and replica ID. The host reserves separate namespaces
for journal tables and each application's generations. Even with local
working data, the journal can contain that application's payloads.

On an unclean exit, never delete a dirty marker or reuse the old object
prefix. The normal open refuses a dirty simulated working image.

1. Stop this member. Release the group and all outstanding database handles.
   Preserve the entire root, including `GROUP`, `log/`, `databases/` and all
   controller sidecars. Retain the simulator, bucket and port.
2. Restore the original host and application settings with creation disabled.
   Allow disk space for reconstruction and checkpoint validation of the entire
   group. Run `DatabaseGroup::rebuild_dirty(node.clone(), apps.clone())?`.
   The return value is the verified local committed index and term.
3. Reopen with `DatabaseGroup::open(node, apps)?`. For Raft, let the member
   catch up and check leader authority before serving writes. Verify known
   keys and resolve outstanding transaction IDs in their original databases.

The repair holds the group and journal locks and starts no election. It
selects fresh generations only for dirty working images. After interruption,
repeat repair for any remaining dirty members. An absent or mismatched
journal, missing catalog, missing selector or damaged authoritative checkpoint
requires restoring a consistent local copy. S3 alone is insufficient.

## Choose the two placements independently

With neither flag, the working database and the journal stay local. Use
`--s3-sim` for the working database and `--journal-s3-sim` for LocalLog or
the local member of a Raft group. The two flags can share a base scope.
The node creates separate object paths per shard, replica and store.
The manager keeps its own local journal.

For a **new disposable shard**, start with empty paths and explicit creation.
Choose one of these commands, then disable creation for future opens.

```sh
# Local working database and tiered journal
mako_node --config shard.json --journal-s3-sim "$scope"
# Both stores tiered
mako_node --config shard.json --s3-sim "$scope" --journal-s3-sim "$scope"
```

### Add journal tiering to a stopped shard

1. Drain writes and migrations, checkpoint and stop the member cleanly.
   Retain a consistent backup of all its local state. Keep a quorum available
   and change one member at a time. Use synchronous persistence, the original
   paths and identities, and `create: false`.
2. Start the normal node with its existing working-store flags and add
   `--journal-s3-sim "$scope"`. Startup validates the local journal and probes
   the simulator before changing the journal format. The node keeps existing
   local SSTs readable. New flushes and compactions write remote tables.
3. Verify the expected commit position and read known keys. Checkpoint,
   stop and reopen with the same flags. Preserve the entire journal directory,
   including `FORMAT`, `JOURNAL-S3`, `base/`, WALs, local SST references and
   snapshot files. Keep every referenced object reachable at the same scope.

**The journal change is one way in this build.** Neither dropping the flag
nor editing the marker converts remote tables back to local files. If startup
was interrupted, retry with the same scope. Never delete references or
reinitialize a member to bypass a failed open. The offline tool can only
reopen an already bound journal. It cannot start a journal cutover.

## Enroll and cut over the working database

The examples here use a local journal. For an already tiered journal, also
pass `--journal-s3-sim "$scope"` to the node and **before** each recovery
subcommand. Use the original journal scope even if the working scope changes.

1. Choose a healthy shard with exactly one synchronous `persistence` or
   `replication` section. Wait for a nonzero committed position. Drain clients
   and migration work. Ask the leader for a shard checkpoint. For example,
   run `mako_admin checkpoint shard 0 --address 127.0.0.1:7000` with the actual
   owner and address. Verify success and ensure the target replica has a
   published covering snapshot and is fully applied. Stop that writer cleanly.
   For Raft, preserve a quorum and work on one stopped member at a time.
2. Set `create` to `false` in the existing journal section. Keep the journal
   directory, schema, group, member identity, manager and durability unchanged.
   Save the new descriptor in a protected location away from both databases.
   Its contents are trusted input. The tool refuses overwrite. For an already
   simulated source include `--s3-sim "$scope"` **before** `enroll`.
3. Choose an unused destination and sibling controller on local disk. Allow
   room for a full local reconstruction, checkpoint, WALs and temporary
   output. The first two commands below leave the old working directory intact.

```sh
mako_s3_recovery --config shard.json enroll /safe/shard.identity
mako_s3_recovery --config shard.json --s3-sim "$scope" \
    rebuild /safe/shard.identity /data/cloud-1
```

4. Record the returned committed index and term. In a copy of the config
   named `cloud.json`, set `engine` to
   `{"kind":"rocksdb","directory":"/data/cloud-1","masstree":false}`.
   Set `masstree` to true only for a build with that engine. Start the node
   with `mako_node --config cloud.json --s3-sim "$scope"`. Wait for
   `MAKO_READY`, read known keys and verify log progress, membership and
   unresolved transactions before admitting traffic. Stop and reopen once
   with the same placement. Check the new shard checkpoint independently.

For a brand-new test database, use new working and log paths and explicit
`create: true` once. Start with the simulator flag, commit, checkpoint and
enroll before simulating loss. Only strict reopen is supported thereafter.

## Failure and rollback

- Before switching, an untouched original pair can resume if authority has
  not advanced. A rejected import leaves the local rebuild selected or an
  incomplete private staging area. Do not admit a partial import. Retry the
  same destination only when the tool verifies its seal, otherwise choose a
  fresh one. Preserve the old files for diagnosis.
- After a crash, blocked publication, missing metadata, unexpected location,
  or failed flush, stop and fence the old process. Keep `.dirty` and the
  old prefix. No forced takeover is supported. Check journal and checkpoint
  health. Rebuild into a fresh directory and prefix with the enrolled identity.
  Restore network access before trying another cloud import. The following
  rollback works while the object service is down **only for a local journal**.

```sh
mako_s3_recovery --config cloud.json rebuild /safe/shard.identity /data/local-2
```

Point a new copy of the config at `/data/local-2`, keep `create` false and
start without `--s3-sim`. Verify the latest committed suffix,
including deletes and prior request outcomes, before resuming. Switching
back to pre-cutover files after later commits is unsafe. Resolve an unknown
request with its original client ID, sequence and intent. Preserve pending
prepares. If the only local journal or base is lost, stop. Use normal Raft
member replacement where a surviving quorum exists.

### Roll back a working database with a tiered journal

Restore access to the original journal objects first. In this example both
stores were tiered. Enroll once while the stopped source is healthy. During
recovery use the saved identity and an unused destination. Keep the journal
flag for all later opens.

```sh
# Before a failure, while the checkpointed source is healthy
mako_s3_recovery --config cloud.json --s3-sim "$scope" --journal-s3-sim "$scope" \
    enroll /safe/both.identity
# After a failure, with the writer fenced
mako_s3_recovery --config cloud.json --journal-s3-sim "$scope" \
    rebuild /safe/both.identity /data/local-3
# In local.json change only the working directory to /data/local-3
mako_node --config local.json --journal-s3-sim "$scope"
```

If a journal table is missing or corrupt, stop and restore the original
object or use normal Raft member replacement. The bucket cannot recover a
lost local authority, even with an assumed window of data loss.

## Offline cleanup and monitoring

Live deletion is disabled. The [cleanup tool](../../scripts/s3_sim_cleanup.py)
only handles clean, superseded working generations under the **same** controller
and namespace as a verified replacement. Stop all writers, readers, transfers
and maintenance first. Keep durable external holds as entries under
`GENERATION.pins/` until their consumers are finished. Inspect `CURRENT`,
`.location`, the replacement and its recovery base before retirement.
Retirement permanently prevents reopen. Supply an actual old generation name.

```sh
python3 scripts/s3_sim_cleanup.py retire /data/cloud-1.mako "$old" --grace-seconds 3600
# After the grace interval and another reachability check
python3 scripts/s3_sim_cleanup.py delete /data/cloud-1.mako "$old" --confirm
```

Repeat the second command after an interruption. Keep `.retired`. Stop on
any changed inventory or unknown object. Dirty or separately controlled
prefixes remain quarantined. There is no journal object collector. Old SSTs
and failed uploads can accumulate. Discard the private Moto process only
after retiring **all** databases and journals that depend on it.

Record committed, applied, materialized and published checkpoint positions
per replica, plus local free space, request errors, bytes and restart duration.
Investigate a growing gap or repeated throttling. Stop cutover on any
checksum or identity error, lost quorum, unexpected dirty marker after
shutdown, checkpoint error or insufficient full-image space. The benchmark
reports [simulator thresholds](../testing/s3-simulation/README.md). There is
no production alerting integration or AWS cost forecast.
