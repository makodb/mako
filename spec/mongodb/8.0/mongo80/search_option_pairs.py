"""Separate local Search IDL checks from opaque definition forwarding."""

from dataclasses import replace

from . import search_indexes, search_service as service
from .operator_trials import SearchCall, failure
from .option_pairs import malformed, monitored
from .placement import cursor
from .routing import WIRE
from .terms import Contains, History, Kind, Number, ok, require


SUITE = "search-option-types"
PREFIX = "search_type_"
FIELDS = ("analyzer", "searchAnalyzer", "mappings", "mappings.dynamic", "mappings.fields",
          "analyzers", "storedSource", "synonyms")
CREATE, UPDATE, DROP = "createSearchIndexes", "updateSearchIndex", "dropSearchIndex"
SCOPE = {CREATE: ("indexes", "indexes[].name", "indexes[].type", "indexes[].definition"),
         UPDATE: ("id", "name", "definition"), DROP: ("id", "name")}
REMOTE = {CREATE: tuple("indexes[].definition." + key for key in FIELDS),
          UPDATE: tuple("definition." + key for key in FIELDS)}
FORWARDED = "option.search_forward"
CONTROL = "option.search_control"
LOCAL = "option.search_type"
# The released peer example deliberately chooses 207 to test propagation.
# It is an input to this script and has no predictive meaning for a hosted service.
PEER_ERROR = {"ok": 0.0, "code": 207, "codeName": "InvalidType", "errmsg": "synthetic definition error"}


def definition():
    item, = [cmd for cmd in search_indexes.definitions(service.COLL)
             if UPDATE in cmd and cmd["name"] == "named"]
    return item["definition"]


def completed(db, cmd):
    result = {"indexesCreated": [service.WORD]} if CREATE in cmd else {}
    return service.Exchange((*WIRE, CONTROL), {**cmd, "$db": db}, ok(**result),
                            peer=(service.management(db, cmd, result),))


def wrong_type(db, cmd, path):
    key = next(iter(cmd))
    bad = malformed(cmd, path)
    if path in SCOPE[key]:
        rule, response, script = LOCAL, failure(None), ()
    else:
        require(path in REMOTE.get(key, ()), "documented inner definition field")
        rule = FORWARDED
        response = Contains({"ok": Number(0), "code": PEER_ERROR["code"], "errmsg": Kind.NONEMPTY},
                            ("indexesCreated",))
        script = (service.management(db, bad, PEER_ERROR),)
    return service.Exchange((*WIRE, rule), {**bad, "$db": db}, response, invalid_type=path, peer=script)


def client(plan):
    ordinary = monitored(plan, "client.search_option")
    calls = []
    for step, call in zip(plan.steps, ordinary.steps, strict=True):
        calls.append(SearchCall(call.rules, call.command, call.request, call.expect, peer=step.peer))
    return replace(ordinary, steps=tuple(calls))


def case(command, selector, *, driver):
    name = PREFIX + command + ("_" + selector if selector else "")
    db = ("c_" if driver else "w_") + name
    steps = list(service.seed(db))
    coll = service.COLL
    model = {"name": service.WORD["name"], "type": "search", "definition": definition()}
    create = {CREATE: coll, "indexes": [model]}
    if command == CREATE:
        cmd = create
    else:
        require(selector in ("id", "name"), "one search index selector")
        steps.append(completed(db, create))
        cmd = {command: coll, selector: service.WORD[selector]}
        if command == UPDATE:
            cmd["definition"] = {**definition(), "storedSource": {"exclude": ["directors", "imdb.rating"]}}
        other = "name" if selector == "id" else "id"
        wrong = {**cmd, other: service.WORD[other]}
        steps.append(service.call(db, "invalid", wrong, failure(72)))
        if command == UPDATE:
            missing = {k: v for k, v in cmd.items() if k != selector}
            steps.append(service.call(db, "invalid", missing, failure(72)))
    for path in SCOPE[command]:
        if path.split(".")[0].removesuffix("[]") in cmd:
            steps.append(wrong_type(db, cmd, path))
    for path in REMOTE.get(command, ()):
        steps.append(wrong_type(db, cmd, path))
    steps.append(completed(db, cmd))
    identity = {"listCollections": 1, "filter": {"name": coll}, "$db": db}
    row = Contains({"name": coll, "type": "collection", "info": Contains({"uuid": service.UUID})})
    steps.append(service.Exchange((*WIRE, "option.search_identity"), identity,
                                  cursor([row], db + ".$cmd.listCollections")))
    plan = History(name, tuple(steps), service.PROFILE)
    return client(plan) if driver else plan


def independent(plan, index):
    # A peer protocol or transport violation is always terminal. This applies
    # only after a fully decoded reply failed an application predicate.
    step = plan.steps[index - 1]
    if step.command not in SCOPE:
        return False
    fields = step.expect.fields
    return fields.get("success") is False or fields.get("ok") == Number(0)


def histories(*, driver):
    yield case(CREATE, None, driver=driver)
    for command in (UPDATE, DROP):
        for selector in ("id", "name"):
            yield case(command, selector, driver=driver)
