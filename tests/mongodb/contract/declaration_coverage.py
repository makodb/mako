"""Cross-reference release grammar, manual inputs and symbolic wire requests."""

from collections import Counter, defaultdict

from mongo80 import legacy_hello, shard_analysis
import matrix
import release_idl
import sources


def field_paths(row, types, prefix="", ancestry=(), private=False):
    """Follow references and anonymous chains. Keep repeated variant paths distinct."""
    for name in row["chains"]:
        if name in ancestry:
            raise ValueError("cyclic anonymous declaration")
        yield from field_paths(types[name], types, prefix, (*ancestry, name), private)
    for item in row["fields"]:
        path = prefix + item["name"]
        private_path = private or item.get("stability") == "internal" or item.get("ignore", False)
        yield path, {**item, "source": row["source"], "symbol": row["symbol"], "privatePath": private_path}
        for name, suffix in release_idl.leaves(item["type"]):
            if types[name]["kind"] == "structs" and name not in ancestry:
                yield from field_paths(types[name], types, path + suffix + ".", (*ancestry, name), private_path)


def declarations(row, types):
    name = row["command"]
    if row["kind"] == "commands":
        yield from field_paths(row, types)
        if "argument" in row:
            for ref, suffix in release_idl.leaves(row["argument"]):
                if types[ref]["kind"] == "structs":
                    yield from field_paths(types[ref], types, name + suffix + ".")
    elif row["kind"] in ("options", "request"):
        prefix = name + "." if row["kind"] == "options" else ""
        for path, item in field_paths(types[row["symbol"]], types, prefix):
            if path != name:
                yield path, item


def present(doc, path):
    first, _, rest = path.partition(".")
    field = first.removesuffix("[]")
    if type(doc) is not dict or field not in doc:
        return False
    value = doc[field]
    if not rest:
        return True
    if first == field:
        return present(value, rest)
    return type(value) is list and any(present(v, rest) for v in value)


def inputs(paths, requests, documented):
    by_path = defaultdict(list)
    for path, item in paths:
        by_path[path].append(item)
    for path, variants in sorted(by_path.items()):
        hits = [(s, witness) for s, witness in requests if present(s.request, path)]
        results = Counter(matrix.outcome(s.expect) for s, _ in hits)
        status = "success" if results["ok"] else "other" if hits else "absent"
        item = {"path": path, "definitions": variants, "manualInput": path in documented,
                "status": status, "occurrences": len(hits), "outcomes": dict(sorted(results.items())),
                "internal": all(f["privatePath"] for f in variants)}
        if hits:
            item["example"] = next((w for s, w in hits if matrix.outcome(s.expect) == "ok"), hits[0][1])
        yield item


def crosswalk(plans, entries):
    rows = sources.rows("declarations")
    types = {r["symbol"]: r for r in rows if "command" not in r}
    records = {r["command"]: r for r in rows if "command" in r}
    if len(records) + len(types) != len(rows) or records.keys() != {r["command"] for r in sources.rows("commands")}:
        raise ValueError("inconsistent command declaration inventory")
    requests = defaultdict(list)
    for plan in plans:
        for index, step in enumerate(plan.steps, 1):
            if "api" not in step.request and type(step) not in (legacy_hello.Greeting, shard_analysis.Analyze):
                requests[step.command].append((step, {"history": plan.name, "step": index}))
    counts, paths, generic, stable = Counter(), Counter(), Counter(), []
    generic_fields = types["GenericArguments"]
    all_requests = [item for items in requests.values() for item in items]
    common = list(inputs(field_paths(generic_fields, types), all_requests, set()))
    generic.update(item["status"] for item in common)
    api = {r["symbol"] for r in sources.rows("stable") if r["role"] == "dbcommand" and r["v1"]}
    for name, entry in entries.items():
        record = records[name]
        counts[record["kind"]] += 1
        if record.get("alias"):
            counts["aliases"] += 1
        if record.get("reply"):
            counts["replies"] += 1
        if "apiVersion" in record and (record["apiVersion"] == "1") != (name in api):
            stable.append(name)
        if len(requests[name]) != entry["rawOperations"]:
            raise ValueError(f"wrong wire selection for {name}")
        manual = {f["path"] for f in entry["fields"] if f["role"] == "option"}
        manual.update(f["path"] for f in entry.get("syntax", {}).get("inputs", []))
        items = list(inputs(declarations(record, types), requests[name], manual))
        for item in items:
            paths[item["status"]] += 1
            if item["internal"]:
                paths["internal"] += 1
            if not item["manualInput"]:
                paths["outsideManualInputs"] += 1
        entry["release"] = {"declaration": record, "inputs": items}
    return {"version": sources.ORIGINS["release"]["version"], "commands": dict(sorted(counts.items())),
            "apiDisagreement": sorted(stable), "types": dict(Counter(t["kind"] for t in types.values())),
            "inputs": dict(sorted(paths.items())), "generic": dict(sorted(generic.items())),
            "genericInputs": common}
