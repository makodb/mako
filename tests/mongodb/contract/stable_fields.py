"""Strict v1 command acceptance. Keep declarations distinct across BSON variants."""

from hashlib import sha256
import json

import release_idl


KINDS = ("inline", "sequence", "client", "routed")
ROUTED = {"insert": "mongoc_collection_insert_one", "find": "mongoc_collection_find_with_opts",
          "commitTransaction": "mongoc_client_session_commit_transaction",
          "abortTransaction": "mongoc_client_session_abort_transaction"}
OPERATIONS = {"BulkWriteUpdateOp": "update", "BulkWriteDeleteOp": "delete", "BulkWriteInsertOp": "insert"}


def inventory(rows):
    types = {r["symbol"]: r for r in rows if "command" not in r}
    local = {r["command"]: list(release_idl.declarations(r, types))
             for r in rows if "command" in r and r.get("apiVersion") == "1"}
    generic = list(release_idl.field_paths(types["GenericArguments"], types))
    entries = {}
    for command, decl in {**local, "*": generic}.items():
        unstable = [p for p, f in decl if f.get("stability") == "unstable"]
        for path, item in decl:
            if item.get("stability") != "stable":
                continue
            key = command, path, item["symbol"]
            if key in entries:
                raise ValueError("repeated stable declaration " + str(key))
            parents = [p for p in unstable if path.startswith((p + ".", p + "[]."))]
            operation = OPERATIONS[item["symbol"]] if command == "bulkWrite" and path.startswith("ops[].") else None
            entries[key] = {"command": command, "path": path, "symbol": key[2],
                            "source": item["source"], "line": item["line"], "ignored": item.get("ignore", False),
                            "unstableParent": min(parents, key=len, default=None), "operation": operation}
    fields = [entries[key] for key in sorted(entries)]
    # Command-local declarations own any shared spellings. No double credit.
    candidates = {}
    for command, decl in sorted(local.items()):
        own = {p for p, _ in decl}
        candidates[command] = [i for i, item in enumerate(fields)
                               if item["command"] == command or item["command"] == "*" and item["path"] not in own]
    return fields, candidates


def document(value):
    from mongo80.terms import Contains
    if type(value) is Contains:
        return value.fields
    return value if type(value) is dict else {}


def present(body, path, operation=None):
    """Only count mandatory values. A matched optional predicate may be absent."""
    from mongo80.terms import IfPresent
    key, _, rest = path.partition(".")
    name = key.removesuffix("[]")
    doc = document(body)
    if name not in doc or isinstance(doc[name], IfPresent):
        return False
    if not rest:
        return True
    if key == name:
        return present(doc[name], rest, operation)
    if type(doc[name]) is not list:
        return False
    for item in doc[name]:
        if operation:
            tags = set(document(item)) & set(OPERATIONS.values())
            if tags != {operation} or not present(item, operation):
                continue
        if present(item, rest):
            return True
    return False


def routed_success(step, result):
    """A helper's success alone does not prove a successful wire transaction."""
    from mongo80.terms import Bind, Ref
    phases = result.get("routerEvents")
    if (step.command not in ROUTED or step.request.get("api") != ROUTED[step.command]
            or type(phases) is not list or len(phases) != 2):
        return False
    begin, end = map(document, phases)
    if (begin.get("phase") != "started" or end.get("phase") != "succeeded"
            or any(item.get("commandName") != step.command for item in (begin, end))):
        return False
    for key in ("requestId", "server"):
        start = begin.get(key)
        if type(start) not in (Bind, Ref) or end.get(key) != Ref(start.name, start.kind):
            return False
    if step.command == "insert":
        return document(result.get("reply")).get("insertedCount") == 1
    if step.command == "find":
        return type(result.get("rows")) is list
    if step.command == "commitTransaction":
        return positive(step.command, result.get("reply"))
    return True


def admitted(step):
    """A successful strict command on the wire or a single required C event with a matching reply."""
    from mongo80.terms import Step
    request, reply = step.request, step.expect
    if type(step) is Step:
        mode = "sequence" if step.sequence else "inline"
    else:
        result = document(reply)
        events = result.get("events")
        if result.get("success") is not True or type(events) is not list or len(events) != 1:
            return
        event = document(events[0])
        if event.get("name") != step.command:
            return
        if request.get("observeRouter") is True:
            if not routed_success(step, result):
                return
            mode = "routed"
        elif request.get("api") == "mongoc_database_command_simple":
            mode = "client"
        else:
            return
        request = document(event.get("command"))
        reply = result.get("reply")
    if (not request or next(iter(request)) != step.command
            or request.get("apiStrict") is not True or request.get("apiVersion") != "1"):
        return
    if mode == "routed" or positive(step.command, reply):
        return mode, request


def positive(command, reply):
    from mongo80.terms import Contains, Number, OneOf
    if type(reply) is OneOf:
        return bool(reply.choices) and all(positive(command, branch) for branch in reply.choices)
    if type(reply) is not Contains or reply.fields.get("ok") != Number(1):
        return False
    if "writeErrors" in reply.fields or "writeConcernError" in reply.fields:
        return False
    if command in ("insert", "update", "delete", "findAndModify", "bulkWrite"):
        if not {"writeErrors", "writeConcernError"} <= set(reply.absent):
            return False
        if command == "bulkWrite":
            n = reply.fields.get("nErrors")
            return type(n) is int and n == 0 or n in (Number(0), Number(0, True))
    return True


def fingerprint(rows):
    return sha256(json.dumps(rows, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def collect(programs, rows, missed):
    fields, candidates = inventory(rows)
    sites = []
    for name, (suite, plan) in sorted(programs.items()):
        for n, step in enumerate(plan.steps, 1):
            if step.command not in candidates:
                continue
            match = admitted(step)
            if match is None:
                continue
            mode, body = match
            hits = [i for i in candidates[step.command] if present(body, fields[i]["path"], fields[i]["operation"])]
            sites.append({"history": name, "step": n, "command": step.command, "suite": suite,
                          "profile": plan.profile, "mode": mode, "fields": hits, "passed": (name, n) not in missed})
    return {"inventorySHA256": fingerprint(fields), "sitesSHA256": fingerprint(sites), "sites": sites}
