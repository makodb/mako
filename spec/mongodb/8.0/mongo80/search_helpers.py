"""Search helper lowering and reply classification on controlled Community failures."""

from . import fail_points, server_faults, server_retries
from .client import Call, ComparedCall
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, OneOf, require


SUITE = "search-helpers"
DB, COLLECTION, NAME = "search_calls", "titles", "title_lookup"
DEFINITION = {"mappings": {"dynamic": True}}
OPTIONS = {"maxTimeMS": 7300, "allowDiskUse": True, "batchSize": 3, "comment": "list-options"}
METHODS = {"create": "createSearchIndexes", "many": "createSearchIndexes", "update": "updateSearchIndex",
           "drop": "dropSearchIndex", "drop_missing": "dropSearchIndex", "all": "aggregate",
           "named": "aggregate", "list_missing": "aggregate"}


def event(method):
    command = METHODS[method]
    body = {command: COLLECTION}
    if method in ("create", "many"):
        names = [NAME] if method == "create" else [NAME, "alt"]
        body["indexes"] = [{"name": key, "definition": DEFINITION} for key in names]
    elif method == "update":
        body.update(name=NAME, definition=DEFINITION)
    elif command == "dropSearchIndex":
        body.update(name=NAME)
    else:
        spec = {} if method == "all" else {"name": NAME}
        body["pipeline"] = [{"$listSearchIndexes": spec}]
        if method != "all":
            body.update({k: v for k, v in OPTIONS.items() if k != "batchSize"})
            body["cursor"] = {"batchSize": OPTIONS["batchSize"]}
        else:
            body["cursor"] = {}
    return {"database": DB, "command": body}


def history(observer, method):
    require(observer in ("node", "python") and method in METHODS, "registered search management helper")
    command = METHODS[method]
    code = 26 if method.endswith("_missing") else 2
    count = 2 if method == "drop_missing" else 1
    req = {"observer": observer, "searchHelper": True, "database": DB, "collection": COLLECTION,
           "method": method, "name": NAME, "definition": DEFINITION, "readConcern": "majority",
           "writeConcern": "majority", "options": OPTIONS if method in ("named", "list_missing") else {},
           "install": server_retries.fail(command, count, errorCode=code), "off": server_faults.OFF}
    result = "suppressed" if method == "drop_missing" else "server"
    if method == "list_missing":
        result = OneOf(("server", "suppressed"))
    expected = {"events": [event(method)] * count, "failures": [code] * count, "outcomes": [result] * count,
                "faults": count, "configured": True, "code": [code if result == "server" else None] * count}
    if method == "list_missing":
        expected["code"] = [OneOf((26, None))]
    label = observer + "_" + method
    step = Check(command, req, ("client.search_helper_" + label,), Contains({**expected, "succeeded": []}))
    if method == "drop_missing":
        outcome = {k: v for k, v in expected.items() if k != "failures"}
        step = ComparedCall.alongside(Call(step.rules, command, req, step.expect),
                                      "client.search_helper_" + observer + "_suppress", Contains(outcome))
    return Program("search_helper_" + label, (step,), fail_points.PROFILE, SUITE, 0)


def histories():
    return [history(driver, key) for driver in ("python", "node") for key in METHODS]
