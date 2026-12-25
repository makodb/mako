"""Enumerate indexed ordinary and capped collections on four published configurations."""

from . import fail_points, replica, server_routers
from .client import Call, ComparedCall
from .driver_helpers import Program
from .terms import Bag, Contains, Elements, Kind, Number, require

SUITE = "enumerate-collections"
PROFILES = {"standalone": fail_points.PROFILE, "primary": replica.VOTERS,
            "secondary": replica.VOTERS, "mongos": server_routers.PROFILE}
CASES = ("names", "capped", "full_filter", "pages")
RULES = {case: "client.list_collections_" + case for case in CASES}
FILTER = {"options.capped": True}
COMMENT = {"stage": "collection inventory"}


def seed():
    return [{"name": name, "options": opts, "index": {"rank": 1}, "document": {"_id": i, "rank": 10 + i}}
            for i, (name, opts) in enumerate((("ordinary", {}), ("limited", {"capped": True, "size": 16384})))]


def row(item):
    opts = {key: Number(v, True) if type(v) is int else v for key, v in item["options"].items()}
    index = Contains({"name": "_id_", "key": {"_id": 1}, "v": 2}, ("ns",))
    return Contains({"name": item["name"], "type": "collection", "options": Contains(opts),
                     "info": Contains({"uuid": Kind.UUID}), "idIndex": index})


def result(req, case, *, release=False):
    db = req["database"]
    initial = {"listCollections": 1, **req["opts"]}
    out = {"success": True, "more": [], "route": True, "sameServer": True}
    if case == "pages":
        out["rows"] = Bag([row(item) for item in req["seed"]])
        extra = {"comment": COMMENT} if release else {}
        more = Contains({"getMore": Kind.LIVE_CURSOR, "collection": "$cmd.listCollections", **extra},
                        () if release else ("comment",))
        out["more"] = Elements({"name": "getMore", "database": db, "command": more}, minimum=1)
    else:
        if case == "names" or release:
            initial["nameOnly"] = True
        names = [item["name"] for item in req["seed"]
                 if case == "names" or item["options"].get("capped")]
        # In the C reading, nameOnly removes options before matching the predicate.
        out["names"] = Bag([] if release else names)
    out["first"] = {"name": "listCollections", "database": db, "command": Contains(initial)}
    return Contains(out, ("error",))


def program(role, case):
    require(role in PROFILES and case in CASES, "enumeration fixture")
    api = "mongoc_database_get_collection_names_with_opts"
    if case == "pages":
        api = "mongoc_database_find_collections_with_opts"
        opts = {"cursor": {"batchSize": 1}, "comment": COMMENT}
    elif case == "names":
        opts = {}
    else:
        opts = {"filter": FILTER}
        if case == "full_filter":
            opts["nameOnly"] = False
    suffix = role + "_" + case
    request = {"database": "enumerate_" + suffix, "collection": "ordinary", "api": api,
               "observeCatalogMember": role, "opts": opts, "seed": seed()}
    check = Call((RULES[case],), "listCollections", request, result(request, case))
    if case in ("capped", "pages"):
        check = ComparedCall.alongside(check, RULES[case] + "_261", result(request, case, release=True))
    return Program("enumerate_" + suffix, (check,), PROFILES[role], SUITE,
                   list(PROFILES).index(role) * len(CASES) + CASES.index(case))


def histories():
    return [program(role, case) for role in PROFILES for case in CASES]
