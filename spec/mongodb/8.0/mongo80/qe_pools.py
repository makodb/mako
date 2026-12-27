"""Automatic decryption on borrowed clients with shared and dedicated vault pools."""

from dataclasses import replace

from . import classic, classic_live, classic_special, queryable as q
from .terms import Bag, Bind, Contains, Kind, Ref, TextIncludes, require


POOLS = "client.qe_pools"
ENABLE = "client.qe_enable_pool"
INVALID = "client.qe_reject_pool"
READ = "client.qe_pool_read"
RELEASE = "client.qe_pool_release"
POOL = "mongoc_client_pool_"
APP, KEYS = "application", "vault"
REJECTIONS = {"single-app": "key vault client pool only applies", "single-key": "key vault client only applies",
              "twice": "Automatic encryption already set"}
CASES = ("dedicated", "shared", *REJECTIONS)


def pool(action, which=APP, events=(), **args):
    return q.call(RELEASE if action == "destroy" else POOLS, POOL + action, queryable=True,
                  qePool=which, events=events, **args)


def enable(mode, master):
    for step in classic_live.configure(master):
        if step.request["api"] != q.ENABLE:
            yield step
            continue
        if mode == "single-key":
            yield q.call(ENABLE, q.OPTS + "set_keyvault_client", queryable=True, slot=1)
        elif mode != "shared":
            yield q.call(ENABLE, q.OPTS + "set_keyvault_client_pool", queryable=True)
        api = q.ENABLE if mode == "single-app" else POOL + "enable_auto_encryption"
        call = q.call(ENABLE, api, queryable=True)
        if mode not in ("single-app", "single-key"):
            yield call
        if mode in REJECTIONS:
            issue = {"success": False, "events": [], "error": Kind.POSITIVE,
                     "invalidArg": mode != "twice", "invalidState": mode == "twice",
                     "message": TextIncludes((REJECTIONS[mode],))}
            yield replace(call, rules=(INVALID,), expect=Contains(issue))


def from_pool(event, which, uid):
    command = event["command"]
    return dict(event, pool=which, command=Contains({**command.fields, "lsid": {"id": uid}}, command.absent))


def read(slot, key, key_source):
    uid = Bind("app", Kind.UUID4, fresh=True) if slot == 0 else Ref("app", Kind.UUID4)
    events = [from_pool(q.event({"find": q.COLL, "filter": {}}), APP, uid)]
    if slot == 0:
        events.append(from_pool(q.lookup([key["_id"]]), key_source, Bind("keys", Kind.UUID4, fresh=True)))
    return q.call(READ, "mongoc_collection_find_with_opts", database=q.DB, collection=q.COLL, filter={},
                  queryable=True, qePool=APP, borrower=slot, events=events,
                  result={"rows": [classic_special.row("string0")]})


def cleanup(which, identifiers):
    events = []
    if identifiers:
        sessions = Bag([{"id": Ref(name, Kind.UUID4)} for name in identifiers])
        command = Contains({"endSessions": sessions}, ("lsid",))
        events.append({"name": "endSessions", "database": "admin", "command": command, "pool": which})
    return pool("destroy", which, events)


def program(mode, inputs):
    require(mode in CASES, "key vault pool scenario")
    key, master, ciphertext = classic.Provider(classic.LOCAL).fixtures(inputs)
    raw = classic_special.row(ciphertext)
    steps = [q.plain(), *q.seed([key]), classic_live.plain_docs([raw])]
    owners = [name for name, needed in ((KEYS, mode not in ("shared", "single-key")), (APP, mode != "single-app"))
              if needed]
    steps.extend(pool("new_with_error", which) for which in owners)
    steps.extend(enable(mode, master))
    sessions = {name: [] for name in owners}
    if mode not in ("single-app", "single-key"):
        key_source = APP if mode == "shared" else KEYS
        sessions[APP].append("app")
        sessions[key_source].append("keys")
        # Both handles are outstanding, so the second read cannot reuse the first handle.
        steps.extend(pool("pop", borrower=i) for i in range(2))
        steps.extend(read(i, key, key_source) for i in range(2))
        steps.extend(pool("push", borrower=i) for i in (1, 0))
    steps.extend(cleanup(owner, sessions[owner]) for owner in reversed(owners))
    steps.append(replace(q.find({}, [raw], plain=True), rules=(READ,)))
    return q.finish("pools-" + mode, steps)


def histories(inputs):
    return [program(mode, inputs) for mode in CASES]
