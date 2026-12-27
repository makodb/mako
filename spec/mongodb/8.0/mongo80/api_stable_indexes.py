"""Strict API v1 index changes by key and name, with matched catalog states."""

from . import api_strict_fields as api, catalog_declarations as catalog, placement
from .terms import Bag, Contains, History, IfPresent, Number, ok, require


SUITE = "stable-index-options"
PREFIX = "api_stable_index_"
COLL = catalog.NAME
ROW = {"_id": 1, "score": 7, "extra": 9}
MAIN = catalog.SECOND
EXTRA = {"name": "extra_desc", "key": {"extra": -1}}
BY_NAME = {"name": MAIN["name"]}
BY_KEY = {"keyPattern": MAIN["key"]}
SELECTORS = {"name": MAIN["name"], "key": MAIN["key"], "array": [MAIN["name"], EXTRA["name"]], "all": "*"}
QUORUM = ("votingMembers", "majority", 0, 1)
INDEX = "api.stable_index"
ALTER = "api.stable_change"
DROP = "api.stable_drop"
CLIENT = "client.stable_index"


def images(hidden=False, seconds=None):
    fields = {}
    if hidden:
        fields["hidden"] = True
    if seconds is not None:
        fields["expireAfterSeconds"] = Number(seconds, True)
    absent = tuple(k for k in ("hidden", "expireAfterSeconds", "unique") if k not in fields)
    return catalog.index(MAIN, absent=absent, **fields)


def history(case, *, driver):
    db = ("c_" if driver else "w_") + PREFIX + case.lower()
    ns = db + "." + COLL
    steps = []

    def issue(rule, body, reply):
        steps.append(api.command(rule, db, body, reply))

    def listing(*indexes):
        batch = Bag([catalog.index(), *indexes])
        issue(INDEX, {"listIndexes": COLL, "cursor": {"batchSize": 10}}, placement.cursor(batch, ns))

    issue(INDEX, {"insert": COLL, "documents": [ROW]}, ok(n=1))
    listing()
    create = {"createIndexes": COLL, "indexes": [MAIN, EXTRA], "v": 2}
    result = ok(numIndexesBefore=1, numIndexesAfter=3)
    profile = "standalone"
    if case.startswith("quorum_"):
        profile = "replica"
        value, = (q for q in QUORUM if case == "quorum_" + str(q))
        create["commitQuorum"] = value
        reported = Number(value, True) if type(value) is int else value
        result = ok(numIndexesBefore=1, numIndexesAfter=3, commitQuorum=IfPresent(reported))
    issue(INDEX, create, result)
    extra = catalog.index(EXTRA)
    listing(images(), extra)

    def change(locator, reply, **option):
        issue(ALTER, {"collMod": COLL, "index": {**locator, **option}}, reply)

    if case in SELECTORS:
        issue(DROP, {"dropIndexes": COLL, "index": SELECTORS[case]}, ok(nIndexesWas=3))
        if case in ("key", "name"):
            listing(extra)
        else:
            listing()
    elif profile == "standalone":
        require(case in ("by_name", "by_key"), "stable index case")
        first, other = (BY_NAME, BY_KEY) if case == "by_name" else (BY_KEY, BY_NAME)
        change(first, ok(hidden_old=False, hidden_new=True), hidden=True)
        listing(images(True), extra)
        no_change = Contains({"ok": Number(1)}, ("hidden_old", "hidden_new"))
        change(other, no_change, hidden=True)
        listing(images(True), extra)
        change(other, ok(hidden_old=True, hidden_new=False), hidden=False)
        listing(images(), extra)
        convert = Contains({"ok": Number(1), "expireAfterSeconds_new": Number(60)}, ("expireAfterSeconds_old",))
        change(first, convert, expireAfterSeconds=60)
        listing(images(seconds=60), extra)
        change(other, ok(expireAfterSeconds_old=Number(60), expireAfterSeconds_new=Number(120)),
               expireAfterSeconds=120)
        listing(images(seconds=120), extra)
    issue(INDEX, {"find": COLL}, placement.cursor([ROW], ns))
    plan = History(PREFIX + case, tuple(steps), profile)
    return api.monitored(plan, CLIENT) if driver else plan


def histories(*, driver):
    for case in (*SELECTORS, "by_name", "by_key", *("quorum_" + str(q) for q in QUORUM)):
        yield history(case, driver=driver)


def independent(plan, index):
    return (3 if plan.name.startswith("driver-") else 2) <= index < len(plan.steps)
