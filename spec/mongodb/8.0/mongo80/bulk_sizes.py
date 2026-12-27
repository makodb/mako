"""Message-size boundaries for acknowledged unencrypted client bulk inserts."""

from dataclasses import replace

from . import bulk_client, stable_client
from .client import Client, ClientHistory, ComparedCall
from .terms import RepeatedText, require

LIMIT = 48_000_000
RESERVE = 1_000
PREFIX = "driver-bulk-size-"
PUBLIC = "client.bulk_size"
RELEASE = "client.bulk_size_261"


def size(value):
    """BSON bytes for this bounded grammar. The sequences have no array keys."""
    if type(value) is dict:
        return 5 + sum(2 + len(k.encode()) + size(v) for k, v in value.items())
    if type(value) is RepeatedText:
        return 5 + value.size
    if type(value) is str:
        return 5 + len(value.encode())
    if type(value) is bool:
        return 1
    require(type(value) is int and -(2**31) <= value < 2**31, "int32 field")
    return 4


def batches(args, release=False):
    """Rebuild first-use namespace indexes for every new message."""
    body = {"bulkWrite": 1, "ordered": args["ordered"], "errorsOnly": not args["verboseResults"]}
    room = LIMIT - RESERVE - size(body)
    models = args["models"]
    i = 0
    while i < len(models):
        ops, info, table = [], [], {}
        op_bytes = ns_bytes = 0
        while i < len(models):
            row = models[i]["insertOne"]
            ns = row["namespace"]
            added = 0 if ns in table else size({"ns": ns})
            op = {"insert": table.get(ns, len(table)), "document": row["document"]}
            amount = size(op)
            cost = op_bytes + amount + added
            if not release:
                cost += ns_bytes
            if cost > room:
                break
            if added:
                table[ns] = len(table)
                info.append({"ns": ns})
                ns_bytes += added
            ops.append(op)
            op_bytes += amount
            i += 1
        require(ops, "insert must fit in an empty message")
        yield {**body, "ops": ops, "nsInfo": info}


def vector(tag, extra, ordered=True, verbose=True):
    """Three distinct keys in A, B, B. Exactly fill the public byte budget, plus extra."""
    names = [f"contract.bulk_size_{tag}_{s}" for s in "abb"]
    body = {"bulkWrite": 1, "ordered": ordered, "errorsOnly": not verbose}
    ops = [{"insert": int(i > 0), "document": {"_id": i, "payload": ""}} for i in range(3)]
    fixed = size(body) + sum(map(size, ops)) + sum(size({"ns": ns}) for ns in set(names))
    room = LIMIT - RESERVE - fixed + extra
    lengths = [room // 3, room // 3, room - 2 * (room // 3)]
    models = []
    for op, ns, n, letter in zip(ops, names, lengths, "abc", strict=True):
        row = op["document"]
        row["payload"] = RepeatedText(letter, n)
        require(size(row) <= 16 * 1024 * 1024, "one insert document fits")
        models.append({"insertOne": {"namespace": ns, "document": row}})
    return {"ordered": ordered, "verboseResults": verbose, "models": models}


def events(expect, args, release):
    original, = expect.fields["events"]
    cmd = original["command"]
    emitted = [{**original, "command": replace(cmd, fields=part)} for part in batches(args, release)]
    return replace(expect, fields={**expect.fields, "events": emitted})


def projected(state):
    for ns, data in state.items():
        reader = Client("bulk_size")
        reader.collection, reader.data = ns.split(".", 1)[1], data
        reader.find({}, sort={"_id": 1}, projection={"_id": 1})
        yield from reader.calls


def history(tag, args):
    # Compute global item indexes and counts separately from transport batching.
    call, after = bulk_client.execute({}, args)
    observed = replace(call, rules=(*call.rules, PUBLIC), expect=events(call.expect, args, False))
    compared = ComparedCall.alongside(observed, RELEASE, events(call.expect, args, True))
    return ClientHistory(PREFIX + tag, (compared, *projected(after)))


def clients():
    for tag, extra, ordered, verbose in (("exact", 0, True, True),
                                         ("next", 1, True, True),
                                         ("split", 512, True, True),
                                         ("summary", 512, False, False)):
        yield history(tag, vector(tag, extra, ordered, verbose))


def independent(plan, index):
    # Only the two ground reads are left after the monitored call.
    from .terms import same_pattern
    return index in (1, 2) and any(same_pattern(plan, p) for p in stable_client.ordinary(clients()))
