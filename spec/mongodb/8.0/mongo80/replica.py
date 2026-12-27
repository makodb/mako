"""A new local one-voter set, bootstrapped from the deployment's own port."""

from dataclasses import replace

from .client import Call, ClientHistory
from .terms import ConfigReplyVersion, Contains, History, Number, Ref, Step, ok, require

SET_NAME = "specRS"
OPLOG_MB = 64
BOOTSTRAP = "replica-init"
SECURE = "secure-replica"
SECURE_INIT = SECURE + "-init"
SECURE_ROUTER = "secure-router"
ROUTER = "router"
ROUTER_INIT = "router-init"
ROUTERS = "two-routers"
ROUTERS_INIT = ROUTERS + "-init"
SHARDS = "two-shards"
SHARDS_INIT = SHARDS + "-init"
SHARD_ROUTERS = "two-shard-routers"
CANDIDATE = "shard-candidate"
MULTI_SHARD = {SHARDS, SHARD_ROUTERS, CANDIDATE}
PRESET = "preset-router"
BALANCED = "balanced-routers"
AUTH_BALANCED = "auth-balanced-routers"
PROXIED = (BALANCED, AUTH_BALANCED)
ROUTED = {ROUTER, ROUTERS, SECURE_ROUTER, PRESET, *PROXIED, *MULTI_SHARD}
STORE = "session-store"
STORE_INIT = STORE + "-init"
SAMPLING = "sampling"
SAMPLING_INIT = SAMPLING + "-init"
VOTERS = "voters"
VOTER_INIT = VOTERS + "-init"
AUTH_REPLICA = "auth-replica"
VAULT = "key-vault-replica"
VAULT_FAULTS = "key-vault-write-concern"
VAULT_PROFILES = (VAULT, VAULT_FAULTS)
QUERYABLE = "queryable-encryption"
SETUPS = {"replica": BOOTSTRAP, SECURE: SECURE_INIT, ROUTER: ROUTER_INIT, SHARDS: SHARDS_INIT, STORE: STORE_INIT,
          SECURE_ROUTER: SECURE_ROUTER + "-init",
          CANDIDATE: CANDIDATE + "-init",
          AUTH_REPLICA: AUTH_REPLICA + "-init",
          **{profile: profile + "-init" for profile in VAULT_PROFILES},
          QUERYABLE: QUERYABLE + "-init",
          BALANCED: BALANCED + "-init",
          AUTH_BALANCED: AUTH_BALANCED + "-init",
          SAMPLING: SAMPLING_INIT, VOTERS: VOTER_INIT, ROUTERS: ROUTERS_INIT,
          SHARD_ROUTERS: SHARD_ROUTERS + "-init", PRESET: PRESET + "-init"}
REOPEN = {"replica", STORE, SHARDS}
CERTS = "tls-files"
X509 = "certificate-users"
AUTH_SINGLE = "auth-standalone"
AUTH_MATRIX = "tls-client-matrix"
TLS = {"secure", SECURE, SECURE_ROUTER, CERTS, X509, AUTH_REPLICA, AUTH_SINGLE, AUTH_BALANCED, AUTH_MATRIX}
MEMBER = Ref("member")
PRIVATE_COMMANDS = {"setDefaultRWConcern", "replSetReconfig", "replSetStepDown", "replSetMaintenance",
                    "replSetSyncFrom", "setQuerySettings", "removeQuerySettings",
                    "killAllSessions", "killAllSessionsByPattern", "appendOplogNote", "replSetResizeOplog",
                    "setUserWriteBlockMode", "setClusterParameter", "setFeatureCompatibilityVersion",
                    "dropConnections", "prepareTransaction"}


def simple_admin(name, rule, steps):
    calls = []
    for s in steps:
        cmd = dict(s.request)
        db = cmd.pop("$db")
        require(db == "admin" and not s.review and not s.pending, "ordinary direct admin command")
        request = {"api": "mongoc_client_command_simple", "database": db, "command": cmd}
        absent = tuple(f for f in ("readConcern", "writeConcern") if f not in cmd)
        direct = {**cmd, "$readPreference": {"mode": "primaryPreferred"}}
        event = {"name": s.command, "database": db, "command": Contains(direct, absent)}
        result = Contains({"events": [event], "success": True, "reply": s.expect}, ("error",))
        calls.append(Call(("client.monitor", rule), s.command, request, result))
    return ClientHistory("driver-" + name, tuple(calls), "replica")


def bootstrap():
    member = {"_id": 0, "host": MEMBER}
    config = {"_id": SET_NAME, "members": [member]}
    result = Contains({"_id": SET_NAME, "members": [Contains(member)], "version": ConfigReplyVersion()})
    status = Contains({"_id": 0, "name": MEMBER, "self": True, "state": 1, "stateStr": "PRIMARY"})

    def admin(rule, request, expect, pending=None):
        return Step(("wire.frame", "wire.body", rule), {**request, "$db": "admin"},
                    expect, pending=pending)

    return History(BOOTSTRAP, (
        admin("replica.initiate", {"replSetInitiate": config}, ok()),
        admin("replica.primary", {"hello": 1},
              ok(isWritablePrimary=True, setName=SET_NAME, hosts=[MEMBER], primary=MEMBER, me=MEMBER,
                 logicalSessionTimeoutMinutes=Number(30, True)),
              pending=ok(isWritablePrimary=False)),
        admin("replica.config", {"replSetGetConfig": 1}, ok(config=result)),
        admin("replica.status", {"replSetGetStatus": 1}, ok(set=SET_NAME, myState=1, members=[status])),
    ), "replica")


def secure_bootstrap():
    # The localhost exception allows initiation. Wait for a writable
    # primary before the first createUser. No unprivileged config read.
    first, ready = bootstrap().steps[:2]
    return History(SECURE_INIT, (
        replace(first, rules=(*first.rules, "wire.secure_init")),
        replace(ready, rules=(*ready.rules, "wire.secure_init", "wire.tls")),
    ), SECURE)
