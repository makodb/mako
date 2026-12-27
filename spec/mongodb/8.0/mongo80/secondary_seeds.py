"""Start with a single known secondary. Compare discovery and direct writes."""

from . import replica
from .client import Call
from .driver_helpers import Program
from .terms import Contains, Kind, Number, require, same_pattern

SUITE = "secondary-seeds"
MODES = ("discover", "direct", "legacy")
DATABASE = "direct_modes"


def program(i, mode, named):
    require(mode in MODES and type(named) is bool, "secondary seed mode")
    direct = {"discover": False, "direct": True, "legacy": None}[mode]
    name = mode + ("_named" if named else "")
    row = {"_id": 1, "path": name}
    ack = direct is False or (direct is None and named)
    query = {"directConnection": direct} if direct is not None else {}
    if named:
        query["replicaSet"] = replica.SET_NAME
    req = {"api": "mongoc_collection_insert_one", "database": DATABASE, "collection": name,
           "document": row, "observeSecondarySeed": query}
    command = {"insert": name, "documents": [row]}
    event = {"name": "insert", "database": DATABASE, "command": Contains(command), "server": Kind.POSITIVE,
             "member": "primary" if ack else "secondary"}
    fields = {"success": ack, "events": [event], "before": [], "after": [row] if ack else [],
              "topology": {"before": True, "after": True}}
    if ack:
        fields["reply"] = Contains({"insertedCount": Number(1, True)})
    else:
        fields["error"] = Contains({"domain": "server", "code": 10107, "message": Kind.NONEMPTY})
    rule = "client.secondary_seed_" + mode
    step = Call((rule,), "insert", req, Contains(fields, ("error",) if ack else ()))
    return Program("secondary_seed_" + name, (step,), replica.VOTERS, SUITE, i)


def histories():
    pairs = ((mode, named) for named in (False, True) for mode in MODES)
    return [program(i, *pair) for i, pair in enumerate(pairs)]


def registered(plan):
    return type(plan) is Program and any(same_pattern(p, plan) for p in histories())
