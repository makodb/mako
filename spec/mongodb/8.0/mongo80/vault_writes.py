"""Rewrap locally and distinguish an applied write from its acknowledgment."""

from dataclasses import replace

from . import key_vault as v, replica, server_faults as faults, vault_explicit as local
from .client import Call
from .terms import Bag, Bind, Contains, DateInterval, IfPresent, Kind, Metric, Number, OneOf, Ref, WallFloor, ok, require


REWRAP = "rewrapManyDataKey"
NAMED = "namedKMS-rewrapManyDataKey"
CONCERN = "client-side-encryption"
TESTS = {REWRAP: (0,), NAMED: (5,), CONCERN: tuple(range(5))}
RESULT = "client.vault_bulk"
EMPTY = "client.vault_no_match"
CHANGE = "client.vault_rewrap"
CONTROL = "client.vault_control"
FAILURE = "client.vault_concern"
VISIBLE = "client.vault_visibility"
METHODS = (REWRAP, "createDataKey", "deleteKey", "addKeyAltName", "removeKeyAltName")
COMMANDS = ("update", "insert", "delete", "findAndModify", "findAndModify")
ISSUE = {"code": 79, "codeName": "UnknownReplWriteConcern", "errmsg": "Triggered by failpoint"}
META = "rewrap_many_datakey_result_"
NO_MATCH = {v.NAMES: "no_matching_keys"}
NAMED_QUERY = {v.NAMES: {"$eq": "local:name1_key"}}
COUNTS = {"nInserted": 0, "nMatched": 1, "nModified": 1, "nRemoved": 0, "nUpserted": 0}


def rewrite(key, provider, *, slot="newMaterial"):
    ref = Ref(slot, Kind.BINARY)
    master = {"provider": provider}
    previous = key["updateDate"]
    generated = type(previous) is Ref
    fields = {"masterKey": master, "keyMaterial": Bind(ref.name, ref.kind, fresh=generated)}
    update = {"$set": fields, "$currentDate": {"updateDate": True}}
    row = Contains({"q": {"_id": key["_id"]}, "u": update,
                    "multi": IfPresent(False), "upsert": IfPresent(False)})
    cmd = {"update": v.COLL, "updates": [row], "ordered": True, **v.WC}
    after = dict(key, masterKey=master, keyMaterial=ref,
                 updateDate=WallFloor((previous,)) if generated else DateInterval(previous.value, 2**63))
    return cmd, after


def rewrap(query, provider, key=None):
    find = {"find": v.COLL, "filter": query, **v.RC}
    events, after = [v.event(find)], None
    if key:
        update, after = rewrite(key, provider)
        events.append(v.event(update))
    op = v.call("rewrap_many_datakey", CHANGE if key else EMPTY, command=find, provider=provider,
                filter=query, expect={"events": events})
    return op, after


def inspect(match, *, count=1):
    counts = {**COUNTS, "nMatched": count, "nModified": count}
    pattern = Contains({**counts, "upserted": IfPresent([]), "writeErrors": IfPresent([])})
    expect = {"events": [], "success": True}
    if match:
        expect["reply"] = pattern
    request = {"api": v.PREFIX + META + "get_bulk_write_result", "vault": True}
    return Call((RESULT,), None, request, Contains(expect, ("error",) if match else ("reply", "error")))


def read(keys):
    return v.readback({"find": v.COLL, "filter": {}, **v.RC}, Bag(keys))


def program_rewrap(row, name):
    _, master = v.fixtures([row])
    keys = v.decoded(row[name])
    matched = name == NAMED
    if matched:
        require(len(keys) == 5 and keys[-1]["masterKey"] == {"provider": local.ALT}
                and keys[-1][v.NAMES] == ["local:name1_key"], "named local source")
        _, second, _ = local.fixture(row[local.EXPLICIT], local.SECOND)
        steps = v.setup(keys, master, provider=local.ALT, additional={local.SECOND: {"key": second}})
        op, updated = rewrap(NAMED_QUERY, local.SECOND, keys[-1])
        after = [*keys[:-1], updated]
    else:
        require(len(keys) == 6 and all(NO_MATCH[v.NAMES] not in k[v.NAMES] for k in keys), "no matching key")
        steps = v.setup(keys, master)
        op, _ = rewrap(NO_MATCH, "local")
        after = keys
    return [*steps, v.call(META + "new", RESULT), op, inspect(matched),
            v.call(META + "destroy", RESULT), read(after)]


def control(i, *, off=False):
    command = {"configureFailPoint": "failCommand", "mode": {"times": 1},
               "data": {"failCommands": [COMMANDS[i]], "writeConcernError": ISSUE}}
    count = Bind(faults.BASE, Kind.NONNEGATIVE)
    if off:
        command = faults.disable(command)
        count = Metric(Ref(faults.BASE, Kind.NONNEGATIVE), 1)
    return replace(faults.control(command, count, shared=True), rules=(CONTROL,))


def write(i, key):
    if i == 0:
        op, updated = rewrap({}, "local", key)
        return [v.call(META + "new", RESULT)], op, [v.call(META + "destroy", RESULT)], [updated]
    if i == 1:
        (before, op, close), created = v.generated(0)
        return [before], op, [close], [key, created]
    if i == 2:
        op = v.erase(key["_id"], 1)
        return [], op, [], []
    op, updated = v.change(key, "new_key_alt_name" if i == 3 else v.PRIMARY, adding=i == 3)
    return [], op, [], [updated]


def visibility(key, after):
    # A failed acknowledgment gives no lower bound for the first
    # majority snapshot. Admit only the two complete states of the
    # single write. On the sole primary both subsequent views are fixed.
    before, committed = read([key]), read(after)
    either = OneOf(tuple(s.expect.fields["reply"] for s in (before, committed)))
    yield v.command(committed.request["command"], either, VISIBLE)
    query = {"find": v.COLL, "filter": {}, "readConcern": {"level": "local"}}
    yield replace(v.readback(query, Bag(after)), rules=(VISIBLE,))
    marker = {"insert": "acknowledged", "documents": [{"_id": 1}], **v.WC}
    yield v.command(marker, ok(n=Number(1, True)), VISIBLE)
    yield replace(committed, rules=(VISIBLE,))


def concern(row, i):
    (_, key), master = v.fixtures([row])
    before, op, close, after = write(i, key)
    # Rewrap asserts isError. The four other published calls require code 79.
    result = Contains({"events": op.expect.fields["events"], "success": False,
                       "error": Kind.POSITIVE if i == 0 else ISSUE["code"]}, ("id",))
    attempt = replace(op, rules=(FAILURE,), expect=result)
    return [*v.setup([key], master), *before, control(i), attempt, control(i, off=True), *close,
            *visibility(key, after)]


def program(row, name, i):
    require(name in TESTS and type(i) is int and i in TESTS[name], "key vault write case")
    if name == CONCERN:
        return replace(v.finish(name, i, concern(row, i)), profile=replica.VAULT_FAULTS)
    return v.finish(name, i, program_rewrap(row, name))


def histories(inputs):
    row, = inputs
    return [program(row, name, i) for name, indices in TESTS.items() for i in indices]
