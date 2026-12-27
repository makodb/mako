"""API v1 instability recorded by the pinned 8.0 command declarations."""

import release_idl


def inventory(rows):
    """Map each unstable path to the first unstable field on its request path."""
    types = {r["symbol"]: r for r in rows if "command" not in r}
    results = {}
    for row in rows:
        if "command" not in row or row.get("apiVersion") != "1":
            continue
        command = row["command"]
        fields = [(p, f) for p, f in release_idl.declarations(row, types) if f.get("stability") == "unstable"]
        for path, field in fields:
            if (command, path) in results:
                raise ValueError(f"ambiguous unstable field {command}.{path}")
            parents = [p for p, _ in fields if path.startswith((p + ".", p + "[]."))]
            results[command, path] = {"root": min(parents, key=len, default=path),
                                      "source": field["source"], "line": field["line"],
                                      "ignored": field.get("ignore", False)}
    if any(f.get("stability") == "unstable" for _, f in release_idl.field_paths(types["GenericArguments"], types)):
        raise ValueError("unreviewed unstable generic argument")
    return results


def roots(paths, commands):
    return {(cmd, path) for (cmd, path), item in paths.items() if cmd in commands and path == item["root"]}


# This table is intentionally independent of the executable history generators.
# It locates each expected trial, control and state check by declaration and name.
READS = frozenset(("find", "aggregate", "count", "listCollections", "listIndexes"))
SEQUENCES = {"insert": "documents", "delete": "deletes", "update": "updates", "bulkWrite": ("ops", "nsInfo")}
FAMILIES = ("read", "write", "catalog", "encrypted", "cursor")
PREFIXES = tuple("api_" + family + "_field_" for family in FAMILIES)
SCHEMA = "encryptedFields."
REQUIRED = SCHEMA + "fields"


def ensure(condition, detail):
    if not condition:
        raise ValueError("strict API evidence: " + detail)


def declarations(rows):
    """Separate command-local stability from the shared generic arguments."""
    from collections import Counter
    types = {r["symbol"]: r for r in rows if "command" not in r}

    def counts(entries):
        result = Counter(field.get("stability", "unspecified") for _, field in entries)
        ensure(result.keys() <= {"stable", "unstable", "internal", "unspecified"}, "unknown stability")
        return dict(result)

    commands = {r["command"]: counts(release_idl.declarations(r, types))
                for r in rows if "command" in r and r.get("apiVersion") == "1"}
    generic = counts(release_idl.field_paths(types["GenericArguments"], types))
    return {"commands": commands, "generic": generic}


def layout(command, path):
    """Return family, setup, observations between the two calls, final checks."""
    if command in READS:
        return "read", ["insert"], [], ["find"]
    if command in SEQUENCES or command == "findAndModify":
        return "write", ["insert"], ["find"], ["find"]
    if command == "getMore":
        return "cursor", ["insert", "find"], [], ["find"]
    collections, indexes = "listCollections", "listIndexes"
    if command == "create":
        family = "encrypted" if path.startswith(SCHEMA) else "catalog"
        return family, [collections], [collections], [collections]
    if command == "drop":
        return "catalog", ["insert"], [collections], [collections]
    if command == "collMod" and path.startswith("timeseries."):
        return "catalog", ["create"], [collections], [collections]
    if command == "dropIndexes" or command == "collMod" and path.startswith("index."):
        return "catalog", ["insert", "createIndexes"], [indexes], [indexes, "find"]
    ensure(command in ("createIndexes", "collMod"), "unknown command " + command)
    check = indexes if command == "createIndexes" else collections
    return "catalog", ["insert"], [check], [check, "find"]


def witnesses(command, path):
    family, setup, between, after = layout(command, path)
    prefix = "api_" + family + "_field_"
    label = path.replace("$", "").replace("[]", "").replace(".", "_")
    if family not in ("encrypted", "cursor"):
        label = command + "_" + label
    forms = [(label, "single", 323)]
    if family == "encrypted":
        # Missing-array cases are priority probes. The required array
        # itself cannot be left out of a well-formed state-name trial.
        field = path.removeprefix(SCHEMA)
        if path == REQUIRED:
            forms = [(field, "single", 323), ("declaration", "populated", 323), ("missing", "missing", 40414)]
        else:
            forms = [(field, "sibling", 323), (field + "_alone", "priority", 40414)]
    modes = ["wire", "client"] + (["sequence"] if command in SEQUENCES else [])
    for name, role, code in forms:
        for mode in modes:
            offset = int(mode == "client")
            trial = len(setup) + 1 + offset
            control = trial + 1 + len(between)
            steps = [None] * offset + setup + [command] + between + [command] + after
            start = "driver-" if mode == "client" else ""
            serial = "seq_" if mode == "sequence" else ""
            yield {"history": start + prefix + serial + name, "mode": mode, "role": role, "code": code,
                   "trial": trial, "control": control, "commands": steps}


def definitions(rows):
    paths = inventory(rows)
    result = {}
    for (command, path), item in sorted(paths.items()):
        if item["root"] != path:
            continue
        for site in witnesses(command, path):
            name = site["history"]
            ensure(name not in result, "duplicate site " + name)
            result[name] = {"command": command, "path": path, **site}
    return result


def planned(names):
    return {name for name in names if name.removeprefix("driver-").startswith(PREFIXES)}


def evidence(rows, names, missed):
    """Reconstruct every site from IDL data, the manifest and failed positions."""
    table = definitions(rows)
    ensure(planned(names) == table.keys(), "wrong strict history inventory")
    items = []
    for key, value in sorted(inventory(rows).items()):
        command, path = key
        items.append({"command": command, "path": path, **value})
    result = []
    for name, site in table.items():
        failures = [n for n in range(1, len(site["commands"]) + 1) if (name, n) in missed]
        result.append({**site, "missed": failures})
    for name, n in missed:
        if name in table:
            ensure(type(n) is int and 1 <= n <= len(table[name]["commands"]), "failure outside " + name)
    return {**declarations(rows), "paths": items, "sites": result}


def validate(programs, rows, missed):
    """Check the actual raw and monitored program at every claimed position."""
    from mongo80 import stable
    from mongo80.terms import Number, same_pattern

    output = evidence(rows, programs, missed)
    for site in output["sites"]:
        name = site["history"]
        suite, plan = programs[name]
        client = site["mode"] == "client"
        command, path = site["command"], site["path"]
        sequence = SEQUENCES[command] if site["mode"] == "sequence" else None
        ensure(suite == "all" and plan.profile == "standalone" and plan.name == name, "wrong profile " + name)
        ensure([s.command for s in plan.steps] == site["commands"], "steps changed " + name)
        for n, step in enumerate(plan.steps, 1):
            if client and n == 1:
                ensure(step.request["api"] == "mongoc_client_set_server_api"
                       and step.request["serverApi"] == {"version": "1", "strict": True}, "client declaration")
                continue
            req = step.request
            reply = step.expect
            if client:
                event, = reply.fields["events"]
                req = event["command"].fields
                ensure(event["name"] == step.command and step.request["api"] == "mongoc_database_command_simple"
                       and same_pattern({**step.request["command"], **stable.STRICT}, req), "started command " + name)
                ensure(reply.fields["success"] is (n != site["trial"]), "C outcome " + name)
                if n == site["trial"]:
                    ensure(reply.fields["error"].fields["code"] == site["code"], "C error " + name)
                reply = reply.fields["reply"]
            ensure(req.get("apiVersion") == "1" and req.get("apiStrict") is True
                   and "apiDeprecationErrors" not in req, "strict declaration " + name)
            if n == site["trial"]:
                ensure(reply.fields["ok"] == Number(0) and reply.fields["code"] == site["code"],
                       "wrong trial reply " + name)
            else:
                ensure(reply.fields["ok"] == Number(1), "unsuccessful control " + name)
        trial, good = (plan.steps[site[key] - 1] for key in ("trial", "control"))
        ensure(all(getattr(s, "sequence", None) == sequence for s in (trial, good)), "wrong encoding " + name)
        a, b = [s.request["command"] if client else s.request for s in (trial, good)]
        check_change(a, b, path, site["role"])
    return output


def check_change(request, control, path, role):
    from copy import deepcopy
    from mongo80.terms import same_pattern
    stripped = deepcopy(request)
    if path.startswith(SCHEMA):
        options = stripped.pop("encryptedFields")
        key = path.removeprefix(SCHEMA)
        if role == "populated":
            ensure(list(options) == ["fields"] and bool(options["fields"]), "populated declaration")
        elif role == "missing":
            ensure(options == {}, "empty declaration")
        elif role == "sibling":
            ensure(list(options) == [key, "fields"] and options["fields"] == [], "state name plus required array")
        elif role == "priority":
            ensure(list(options) == [key], "only the state name")
        else:
            ensure(options == {"fields": []}, "only the required array")
    else:
        target = stripped
        parent, _, key = path.rpartition(".")
        if parent.endswith("[]"):
            rows = target[parent[:-2]]
            ensure(sum(key in row for row in rows) == 1, "single changed item " + path)
            target, = (row for row in rows if key in row)
        elif parent:
            target = target[parent]
        ensure(key in target, "missing trial field " + path)
        del target[key]
    ensure(same_pattern(stripped, control), "additional command difference " + path)
