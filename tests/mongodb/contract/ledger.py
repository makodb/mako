"""Map published fields and operators to inputs and source-linked witnesses."""

from collections import Counter, defaultdict

from mongo80 import fields, shard_analysis
from mongo80.terms import Contains, Number
import sources


def options(plans, only=None):
    requests = defaultdict(list)
    negatives = set()
    for plan in plans:
        for step in plan.steps:
            if "api" not in step.request and type(step) is not shard_analysis.Analyze:
                if step.invalid_type is not None:
                    if (type(step.invalid_type) is not str or not step.invalid_type
                            or type(step.expect) is not Contains or step.expect.fields.get("ok") != Number(0)):
                        raise ValueError("invalid_type requires a path and a command rejection")
                    negatives.add((step.command, len(requests[step.command]), step.invalid_type))
                requests[step.command].append(step)
    totals = Counter()
    commands = {}
    known_tables = set()
    included = set()
    reviewed = set()
    bindings = set()
    for command in sources.rows("commands"):
        name = command["command"]
        records = []
        for table in command["tables"]:
            shared = "source" in table
            if shared:
                anchor = (name, table["includeLine"], table["source"], table["line"])
                if anchor in included:
                    raise ValueError(f"duplicate included table {anchor}")
                included.add(anchor)
            else:
                known_tables.add((name, table["line"]))
            for row, symbol in table["rows"].items():
                info = {}
                if shared:
                    role, path, info = fields.included(anchor, int(row), symbol)
                else:
                    role, path = fields.locate(name, table["line"], int(row), symbol)
                label = table.get("types", {}).get(row)
                item = {"line": int(row), "role": role, "path": path, "typeLabel": label, **info}
                label = item.get("effectiveType", label)
                cell = (name, table["line"], int(row), symbol)
                if not shared and cell in fields.ROW_REVIEWS:
                    bindings.add(cell)
                    _, _, form, *lines = fields.ROW_REVIEWS[cell]
                    item.update(sourceCell=symbol, evidence=[
                        f"manual/reference/command/{name}.txt#{span}" for span in lines])
                    if form:
                        occurrences = sum(fields.user_form(s.request.get(path)) == form for s in requests[name]
                                          if path != s.invalid_type)
                        item.update(form=form, occurrences=occurrences,
                                    status="witnessed" if occurrences else "open")
                        if occurrences:
                            totals["witnessedVariant"] += 1
                key = (name, int(row), path, label)
                if not shared and key in fields.REFINEMENTS:
                    reviewed.add(key)
                    label, rule = fields.REFINEMENTS[key]
                    item.update(effectiveType=label, typeRule=rule)
                totals[role] += 1
                if role in ("argument", "option"):
                    checks = []
                    for index, step in enumerate(requests[name]):
                        found = [fields.compatible(label, v) for v in fields.values(step.request, path)]
                        if step.invalid_type == path:
                            if found != [False]:
                                raise ValueError(f"{name}.{path} requires one known type mismatch")
                            negatives.discard((name, index, path))
                            item["invalidOccurrences"] = item.get("invalidOccurrences", 0) + 1
                            totals["invalidOccurrences"] += 1
                        elif False in found:
                            source = table.get("source", "manual")
                            raise ValueError(f"{name}.{path} expected {label} at {source} line {row}")
                        else:
                            checks.extend(found)
                    item["occurrences"] = len(checks)
                    item["status"] = "witnessed" if checks else "open"
                    item["typeChecked"] = bool(checks) and None not in checks
                    if checks:
                        totals["witnessed" + role.title()] += 1
                        if item["typeChecked"]:
                            totals["typeChecked"] += 1
                records.append(item)
        if not records:
            totals["withoutFieldTable"] += 1
        if only is None or name == only:
            commands[name] = {"removed": command["removed"], "notices": command.get("notices", {}),
                              "rawOperations": len(requests[name]),
                              "fields": records}
    if negatives:
        raise ValueError(f"unmatched invalid_type path {sorted(negatives)[0]}")
    if not set(fields.PARENTS).union(fields.OUTPUT) <= known_tables:
        raise ValueError("reviewed table locations changed")
    if included != fields.INCLUDED.keys():
        raise ValueError("reviewed included table locations changed")
    if reviewed != fields.REFINEMENTS.keys():
        raise ValueError("reviewed field type locations changed")
    if bindings != fields.ROW_REVIEWS.keys():
        raise ValueError("reviewed field binding locations changed")
    if only and not commands:
        raise ValueError(f"unknown command {only}")
    totals.setdefault("unresolved", 0)
    return dict(totals), commands


def operator_sources(rules):
    by_source = defaultdict(list)
    for key, rule in rules.items():
        for path in {ref.partition("#")[0] for ref in rule["evidence"]}:
            by_source[path].append(key)
    return {r["page"]: by_source[sources.operator_path(r["page"])] for r in sources.rows("operators")}


def driver_options(plans):
    keys = Counter()
    for history in plans:
        for step in history.steps:
            if api := step.request.get("api"):
                parser = api.removeprefix("mongoc_collection_")
                keys.update((parser, key) for key in step.request.get("opts", {}))
    return {p["parser"]: {key: keys[(p["parser"], key)] for key in p["recognizedKeys"]}
            for p in sources.rows("options")}
