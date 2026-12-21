"""Map published fields and operators to inputs and source-linked witnesses."""

from collections import Counter, defaultdict

from mongo80 import fields
import sources


def options(plans, only=None):
    requests = defaultdict(list)
    for plan in plans:
        for step in plan.steps:
            if "api" not in step.request:
                requests[step.command].append(step.request)
    totals = Counter()
    commands = {}
    known_tables = set()
    reviewed = set()
    bindings = set()
    for command in sources.rows("commands"):
        name = command["command"]
        records = []
        for table in command["tables"]:
            known_tables.add((name, table["line"]))
            for row, symbol in table["rows"].items():
                role, path = fields.locate(name, table["line"], int(row), symbol)
                label = table.get("types", {}).get(row)
                item = {"line": int(row), "role": role, "path": path, "typeLabel": label}
                cell = (name, table["line"], int(row), symbol)
                if cell in fields.ROW_REVIEWS:
                    bindings.add(cell)
                    _, _, form, *lines = fields.ROW_REVIEWS[cell]
                    item.update(sourceCell=symbol, evidence=[
                        f"manual/reference/command/{name}.txt#{span}" for span in lines])
                    if form:
                        occurrences = sum(fields.user_form(r.get(path)) == form for r in requests[name])
                        item.update(form=form, occurrences=occurrences,
                                    status="witnessed" if occurrences else "open")
                        if occurrences:
                            totals["witnessedVariant"] += 1
                key = (name, int(row), path, label)
                if key in fields.REFINEMENTS:
                    reviewed.add(key)
                    label, rule = fields.REFINEMENTS[key]
                    item.update(effectiveType=label, typeRule=rule)
                totals[role] += 1
                if role in ("argument", "option"):
                    samples = [v for doc in requests[name] for v in fields.values(doc, path)]
                    checks = [fields.compatible(label, v) for v in samples]
                    if False in checks:
                        raise ValueError(f"{name}.{path} expected {label} at manual line {row}")
                    item["occurrences"] = len(samples)
                    item["status"] = "witnessed" if samples else "open"
                    if samples:
                        totals["witnessed" + role.title()] += 1
                        if None not in checks:
                            totals["typeChecked"] += 1
                records.append(item)
        if not records:
            totals["withoutFieldTable"] += 1
        if only is None or name == only:
            commands[name] = {"removed": command["removed"], "notices": command.get("notices", {}),
                              "rawOperations": len(requests[name]),
                              "fields": records}
    if not set(fields.PARENTS).union(fields.OUTPUT) <= known_tables:
        raise ValueError("reviewed table locations changed")
    if reviewed != fields.REFINEMENTS.keys():
        raise ValueError("reviewed field type locations changed")
    if bindings != fields.ROW_REVIEWS.keys():
        raise ValueError("reviewed field binding locations changed")
    if only and not commands:
        raise ValueError(f"unknown command {only}")
    totals.setdefault("unresolved", 0)
    return dict(totals), commands


def operator_sources(rules):
    pages = {}
    for row in sources.rows("operators"):
        source = "manual/reference/operator/" + row["page"] + "#"
        touched = [key for key, rule in rules.items()
                   if any(ref.startswith(source) for ref in rule["evidence"])]
        pages[row["page"]] = touched
    return pages


def driver_options(plans):
    keys = Counter()
    for history in plans:
        for step in history.steps:
            if api := step.request.get("api"):
                parser = api.removeprefix("mongoc_collection_")
                keys.update((parser, key) for key in step.request.get("opts", {}))
    return {p["parser"]: {key: keys[(p["parser"], key)] for key in p["recognizedKeys"]}
            for p in sources.rows("options")}
