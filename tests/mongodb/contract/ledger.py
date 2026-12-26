"""Map published fields and operators to inputs and source-linked witnesses."""

from collections import Counter, defaultdict

from mongo80 import command_aliases, fields, legacy_hello, prepared, shard_analysis, syntax
from mongo80 import rotation_bson
from mongo80.terms import Contains, Number
import sources


def alternate_inputs(name, slots, requests, totals, negatives=None):
    path, rule, specs = syntax.ALTERNATE[name]
    expected = [{"source": path, "line": line, "path": field, "form": form, "rule": rule}
                for line, field, form, _ in specs]
    if slots != expected:
        raise ValueError(f"stale alternate syntax for {name}")
    totals["alternatePages"] += 1
    checked = []
    for slot in slots:
        key, label = slot["path"], slot["form"]
        witnessed = positive = excluded = invalid = 0
        for index, step in enumerate(requests):
            if name == "applyOps" and "restricted.apply" in step.rules:
                # A no-role sentinel is an authorization check. It cannot supply an entry array.
                if (type(step.request[name]) is not int or step.request[name] != 1 or
                        step.expect.fields.get("ok") != Number(0)):
                    raise ValueError("invalid restricted applyOps sentinel")
                excluded += 1
                continue
            if step.invalid_type == key:
                # A different mechanism name still has BSON string type.
                if (name != "authenticate" or key not in ("mechanism", "user")
                        or key not in step.request or syntax.accepts("string", step.request[key]) is not False
                        or step.expect.fields.get("ok") != Number(0)):
                    raise ValueError(f"expected one X.509 string type mismatch at {name}.{key}")
                if negatives is not None:
                    negatives.remove((name, index, key))
                invalid += 1
                continue
            if name == "authenticate" and key == "user" and key not in step.request:
                continue
            if key not in step.request or syntax.accepts(label, step.request[key]) is not True:
                raise ValueError(f"expected {label} for {name}.{key}")
            witnessed += 1
            if slot["rule"] in step.rules and step.expect.fields.get("ok") == Number(1):
                positive += 1
        # A focused selection may include only rejection cases or omit this command entirely.
        totals["alternateWitnessed" if positive else "alternateOpen"] += 1
        checked.append({**slot, "occurrences": witnessed, "positiveRuleUses": positive, "excluded": excluded})
        if invalid:
            checked[-1]["invalidOccurrences"] = invalid
            totals["alternateInvalidOccurrences"] += invalid
            totals["alternatePathsWithRejection"] += 1
        totals["alternatePaths"] += 1
    return checked


def templates(requests, commands, totals, pages, negatives):
    reviewed = set()
    for source in sources.rows("syntax"):
        name = source["command"]
        if name in reviewed:
            raise ValueError(f"duplicate syntax page {name}")
        reviewed.add(name)
        expected = [(name, syntax.ARGUMENTS[name])] if name in syntax.ARGUMENTS else []
        expected += [item for slots in syntax.SUPPLEMENT.get(name, {}).values() for item in slots.items()]
        if [(f["path"], f["form"]) for f in source["inputs"]] != expected:
            raise ValueError(f"stale syntax inventory for {name}")
        items = []
        for slot in source["inputs"]:
            path, label = slot["path"], slot["form"]
            totals["syntaxInput"] += 1
            if label is None:
                items.append({**slot, "status": "unresolved", "occurrences": 0})
                totals["syntaxUnresolved"] += 1
                continue
            positive = invalid = 0
            for index, step in enumerate(requests[name]):
                checks = [syntax.accepts(label, v) for v in syntax.values(step.request, path)]
                if step.invalid_type == path:
                    if len(checks) != 1 or checks[0] is not False:
                        raise ValueError(f"{name}.{path} requires one known syntax mismatch")
                    negatives.remove((name, index, path))
                    invalid += 1
                elif any(result is not True for result in checks):
                    raise ValueError(f"{name}.{path} expected {label} at syntax line {slot['line']}")
                else:
                    positive += len(checks)
            totals["syntaxWitnessed" if positive else "syntaxOpen"] += 1
            item = {**slot, "status": "witnessed" if positive else "open", "occurrences": positive}
            if invalid:
                item["invalidOccurrences"] = invalid
                totals["syntaxInvalidOccurrences"] += invalid
                totals["syntaxPathsWithRejection"] += 1
            items.append(item)
        totals["syntaxReviewed" if items else "syntaxMissing"] += 1
        if name in syntax.OTHER:
            alternate = alternate_inputs(name, source.get("alternate"), requests[name], totals, negatives)
            source = {**source, "alternate": alternate}
        if name in commands:
            commands[name]["syntax"] = {**source, "inputs": items}
    if reviewed != pages:
        raise ValueError("missing or stale syntax page")


def options(plans, only=None):
    requests = defaultdict(list)
    negatives = set()
    for plan in plans:
        for step in plan.steps:
            if ("api" not in step.request and step.command != prepared.SETUP and
                    type(step) not in (shard_analysis.Analyze, legacy_hello.Greeting)):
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
    nonstandard = set()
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
                        key = path
                        if role == "argument" and type(step) is command_aliases.Alias:
                            # The manual names the command. Its wire argument is
                            # the first value even if the spelling is an alias.
                            key = next(iter(step.request))
                            if command_aliases.NAMES.get(key) != path:
                                raise ValueError(f"unexpected argument spelling {key} for {path}")
                        found = [fields.compatible(label, v) for v in fields.values(step.request, key)]
                        if step.invalid_type == path:
                            if found != [False]:
                                raise ValueError(f"{name}.{path} requires one known type mismatch")
                            negatives.discard((name, index, path))
                            item["invalidOccurrences"] = item.get("invalidOccurrences", 0) + 1
                            totals["invalidOccurrences"] += 1
                        elif rotation_bson.generic_only(step, path):
                            if label != "string" or found != [False]:
                                raise ValueError("unexpected logRotate comment declaration")
                            item["genericOccurrences"] = item.get("genericOccurrences", 0) + 1
                            totals["genericRotationComments"] += 1
                        elif fields.omitted_find_document(step, path):
                            if found != [False] or step.expect.fields.get("ok") != Number(1):
                                raise ValueError(f"invalid find null omission at {path}")
                            item["ignoredOccurrences"] = item.get("ignoredOccurrences", 0) + 1
                            totals["ignoredFindDocuments"] += 1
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
            if not command["removed"]:
                nonstandard.add(name)
        if only is None or name == only:
            commands[name] = {"removed": command["removed"], "notices": command.get("notices", {}),
                              "deployments": command["deployments"],
                              **({"firstArgument": command["firstArgument"]} if "firstArgument" in command else {}),
                              **({"writeConcern": command["writeConcern"]} if not command["removed"] else {}),
                              **({"concernDefaults": command["concernDefaults"]} if not command["removed"] else {}),
                              "rawOperations": len(requests[name]),
                              "fields": records}
    templates(requests, commands, totals, nonstandard, negatives)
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
