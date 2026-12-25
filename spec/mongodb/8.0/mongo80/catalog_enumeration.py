"""Catalog enumeration on the four deployments from the public driver test plans."""

from . import enumerate_collections as collections
from .client import Call
from .driver_helpers import Program
from .terms import Bag, Contains, DatabaseListing, OrderedDocument, require

SUITE = "enumerate-catalog"
SUITES = (collections.SUITE, SUITE)
CASES = ("indexes", "missing", "databases", "names")
RULES = {case: "client.inventory_" + case for case in CASES}


def indexes():
    return [{"key": {"rank": 1}, "name": "rank_1"},
            {"key": {"name": 1, "dob": -1}, "name": "name_1_dob_-1"},
            {"key": {"email": 1}, "name": "email_1", "unique": True}]


def index_call(request, case):
    options = {"comment": {"stage": "index inventory"}}
    req = {**request, "api": "mongoc_collection_find_indexes_with_opts", "opts": options}
    descriptions = []
    if case == "indexes":
        req["indexes"] = indexes()
        req["document"] = {"_id": 1, "rank": 3, "name": "Sam", "dob": 1986, "email": "sam@example.invalid"}
        descriptions = [{"name": "_id_", "key": {"_id": 1}}, *req["indexes"]]
    rows = [Contains({**spec, "v": 2, "key": OrderedDocument(spec["key"])}, ("ns",)) for spec in descriptions]
    first = {"name": "listIndexes", "database": req["database"],
             "command": Contains({"listIndexes": req["collection"], "cursor": {}, **options})}
    expect = {"first": first, "more": [], "route": True, "sameServer": True, "success": True,
              "rows": Bag(rows), "indexNames": Bag([s["name"] for s in descriptions])}
    return Call((RULES[case],), "listIndexes", req, Contains(expect, ("error",)))


def database_call(request, case):
    names = case == "names"
    api = "mongoc_client_get_database_names_with_opts" if names else "mongoc_client_find_databases_with_opts"
    options = {"comment": {"stage": "database inventory"}, "authorizedDatabases": False}
    db = request["database"]
    req = {**request, "api": api, "opts": options, "newDatabase": db + "_second", "document": {"_id": 1}}
    initial = {"listDatabases": 1, **options}
    if names:
        initial["nameOnly"] = True
    first = {"name": "listDatabases", "database": "admin",
             "command": Contains(initial, () if names else ("nameOnly",))}
    # Compare with a pre-mutation inventory on the same member. Leave its system names unbound.
    expect = {"first": first, "more": [], "route": True, "sameServer": True, "success": True,
              "before": DatabaseListing(db, False, True), "added": [db, req["newDatabase"]], "removed": [],
              "names" if names else "rows": DatabaseListing(db, True, names)}
    router = request["observeCatalogMember"] == "mongos"
    if router:
        expect["local"] = False
    if not names:
        expect.update(addedEmpty=[False, False], shardDetails=router)
    return Call((RULES[case],), "listDatabases", req, Contains(expect, ("error",)))


def program(role, case):
    require(role in collections.PROFILES and case in CASES, "catalog enumeration fixture")
    name = "enumerate_catalog_" + role + "_" + case
    request = {"database": name, "collection": "inventory", "observeCatalogMember": role}
    build = index_call if case in ("indexes", "missing") else database_call
    return Program(name, (build(request, case),), collections.PROFILES[role], SUITE,
                   list(collections.PROFILES).index(role) * len(CASES) + CASES.index(case))


def histories():
    return [program(role, case) for role in collections.PROFILES for case in CASES]


def registered():
    return [*collections.histories(), *histories()]
