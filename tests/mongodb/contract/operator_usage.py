"""Classify syntax in contract inputs by the manual's operator roles.

An occurrence proves only that the input contains the form. Never scan
server results, literal payloads, command metadata or opaque driver values.
"""

from collections import Counter, defaultdict
import re

from mongo80 import operator_trials, shard_analysis
from mongo80.terms import Contains, IfPresent
import matrix
import sources


def doc(value):
    if type(value) is Contains:
        return value.fields
    return value if type(value) is dict else {}


def array(value):
    return value if type(value) is list else ()


def expression(value):
    for entry in array(value):
        yield from expression(entry)
    for key, argument in doc(value).items():
        if key.startswith("$"):
            yield "expression", key
        if key not in ("$literal", "$const", "$meta"):
            yield from expression(argument)


def condition(test):
    for operator, arg in doc(test).items():
        if not operator.startswith("$"):
            continue
        yield "query", operator
        if operator == "$elemMatch":
            yield from predicate(arg, element=True)
        elif operator == "$not":
            yield from condition(arg)
        elif operator == "$all":
            for value in array(arg):
                if "$elemMatch" in doc(value):
                    yield from condition(value)
        elif operator in ("$geoWithin", "$near", "$nearSphere", "$geoIntersects"):
            for key in doc(arg):
                if key.startswith("$"):
                    yield "query", key


def predicate(selector, *, element=False):
    for key, arg in doc(selector).items():
        if not key.startswith("$"):
            yield from condition(arg)
        elif key in ("$and", "$or", "$nor"):
            yield "query", key
            for child in array(arg):
                yield from predicate(child, element=element)
        elif key == "$sampleRate":
            # The aggregation reference declares the match option as an expression.
            yield "expression", key
        elif element and key not in ("$expr", "$where", "$text", "$jsonSchema"):
            yield from condition({key: arg})
        else:
            yield "query", key
            if key == "$expr":
                yield from expression(arg)


def projection(fields):
    for name, arg in doc(fields).items():
        if name.endswith(".$"):
            yield "projection", "$"
        if "$elemMatch" in doc(arg):
            yield "projection", "$elemMatch"
            yield from predicate(doc(arg)["$elemMatch"], element=True)
        elif "$slice" in doc(arg):
            yield "projection", "$slice"
        else:
            yield from expression(arg)


def update(changes):
    if type(changes) is list:
        yield from pipeline(changes)
    for key, fields in doc(changes).items():
        if not key.startswith("$"):
            continue
        yield "update", key
        for name, value in doc(fields).items():
            for part in name.split("."):
                if part in ("$", "$[]"):
                    yield "update", part
                elif re.fullmatch(r"\$\[[a-z][a-zA-Z0-9]*\]", part):
                    yield "update", "$[<identifier>]"
            if key in ("$push", "$addToSet") and "$each" in doc(value):
                for flag in doc(value):
                    if flag in ("$each", "$position", "$slice", "$sort"):
                        yield "update", flag
            if key == "$pull":
                yield from predicate(value, element=True)


def accumulators(fields, role):
    for spec in doc(fields).values():
        for key, arg in doc(spec).items():
            if key.startswith("$"):
                yield role, key
                yield from expression(arg)


def pipeline(stages):
    for stage in array(stages):
        for name, arg in doc(stage).items():
            if not name.startswith("$"):
                continue
            yield "pipeline", name
            spec = doc(arg)
            if name == "$match":
                yield from predicate(arg)
            elif name in ("$project", "$set", "$addFields", "$replaceRoot", "$replaceWith",
                          "$sortByCount", "$redact", "$sort"):
                yield from expression(arg)
            elif name == "$group":
                yield from expression(spec.get("_id"))
                yield from accumulators({k: v for k, v in spec.items() if k != "_id"}, "group")
            elif name in ("$bucket", "$bucketAuto"):
                yield from expression(spec.get("groupBy"))
                yield from accumulators(spec.get("output"), "group")
            elif name == "$setWindowFields":
                yield from expression(spec.get("partitionBy"))
                yield from accumulators(spec.get("output"), "window")
            elif name in ("$lookup", "$unionWith", "$merge"):
                yield from expression(spec.get("let"))
                yield from pipeline(spec.get("whenMatched" if name == "$merge" else "pipeline"))
            elif name in ("$facet", "$rankFusion"):
                branches = spec if name == "$facet" else doc(doc(spec.get("input")).get("pipelines"))
                for branch in branches.values():
                    yield from pipeline(branch)
            elif name == "$graphLookup":
                yield from expression(spec.get("startWith"))
                yield from predicate(spec.get("restrictSearchWithMatch"))
            elif name == "$geoNear":
                yield from predicate(spec.get("query"))
            elif name == "$fill":
                yield from expression(spec.get("partitionBy"))
                for output in doc(spec.get("output")).values():
                    yield from expression(doc(output).get("value"))


def command(name, request):
    spec = doc(request)
    if name in ("find", "findAndModify", "aggregate", "update", "delete", "bulkWrite"):
        yield from expression(spec.get("let"))
    if name in ("find", "listCollections", "listDatabases"):
        yield from predicate(spec.get("filter"))
        if name == "find":
            yield from projection(spec.get("projection"))
            yield from expression(spec.get("sort"))
    elif name in ("count", "distinct", "findAndModify", "mapReduce"):
        yield from predicate(spec.get("query"))
        if name == "findAndModify":
            yield from update(spec.get("update"))
            yield from projection(spec.get("fields"))
            for constraint in array(spec.get("arrayFilters")):
                yield from predicate(constraint)
    elif name == "aggregate":
        yield from pipeline(spec.get("pipeline"))
    elif name in ("update", "delete", "bulkWrite"):
        bulk = name == "bulkWrite"
        for item in array(spec.get("ops" if bulk else name + "s")):
            stmt = doc(item)
            yield from predicate(stmt.get("filter" if bulk else "q"))
            yield from update(stmt.get("updateMods" if bulk else "u"))
            yield from expression(stmt.get("c"))
            for constraint in array(stmt.get("arrayFilters")):
                yield from predicate(constraint)
    elif name in ("create", "collMod"):
        yield from predicate(spec.get("validator"))
        yield from pipeline(spec.get("pipeline"))
    elif name == "createIndexes":
        for idx in array(spec.get("indexes")):
            yield from predicate(doc(idx).get("partialFilterExpression"))


def sources_by_role():
    items = {}
    for page in sources.rows("operators"):
        for role, symbol, line in page["declarations"]:
            items[role, symbol] = {"declaration": f"{sources.operator_path(page['page'])}#L{line}",
                                   "page": page["page"], "references": []}
    for ref in sources.rows("references"):
        item = items.setdefault((ref["role"], ref["symbol"]), {"declaration": None, "page": None})
        item["references"] = ref["references"]
        if "stageDescription" in ref:
            item["stageDescription"] = ref["stageDescription"]
    return items


def commands(step):
    if type(step) is shard_analysis.Analyze:
        return
    if "api" not in step.request:
        result = matrix.outcome(step.expect)
        if result == "ok" and "writeErrors" in doc(step.expect):
            result = "itemErrors"
        yield step.command, step.request, result
        return
    for item in step.expect.fields["events"]:
        optional = isinstance(item, IfPresent)
        event = item.pattern if optional else item
        yield event["name"], event["command"], "optionalC" if optional else "requiredC"


def cites(evidence, source):
    """Match the pinned line within an explicit citation on the same rule."""
    page, line = source.rsplit("#L", 1)
    for span in evidence:
        path, lines = span.rsplit("#L", 1)
        if path == page:
            start, _, end = lines.partition("-L")
            if int(start) <= int(line) <= int(end or start):
                return True
    return False


def collect(plans, citations, rules):
    by_role = sources_by_role()
    for key, row in by_role.items():
        row.update(occurrences=Counter(), profiles=Counter(), examples={}, citedOnStep=Counter())
        if "stageDescription" in row:
            row["stageCitations"] = Counter()
    for plan in plans:
        for index, step in enumerate(plan.steps, 1):
            for name, body, category in commands(step):
                for key in set(command(name, body)):
                    if key not in by_role:
                        continue
                    row = by_role[key]
                    row["occurrences"][category] += 1
                    row["profiles"][plan.profile] += 1
                    row["examples"].setdefault(category, {"history": plan.name, "step": index, "command": name})
                    for rule in step.rules:
                        if rule in citations.get(row["page"], ()):
                            row["citedOnStep"][rule] += 1
                        if "stageDescription" in row:
                            refs = rules[rule]["evidence"]
                            if (cites(refs, row["stageDescription"]["source"])
                                    and any(cites(refs, source) for source in row["references"])):
                                row["stageCitations"][rule] += 1
    return {role + " " + name: row for (role, name), row in sorted(by_role.items())}


def constraint_evidence(samples, forms):
    """Credit the named operand only after its full control, rejection and readback."""
    pairs = defaultdict(dict)
    for name, records in samples.items():
        before = [item.command for _, item, _ in records[:-3]]
        watch = [item.command for _, item, _ in records[:-2]] == ["insert", "aggregate", "killCursors"]
        flags = before == ["insert", "getParameter"]
        search = before == ["insert", "listCollections"]
        if ([row[0] for row in records] != list(range(1, len(records) + 1))
                or not (watch or flags or search) and before not in (["insert"], ["insert", "createIndexes"])):
            raise ValueError("operator constraint needs consecutive setup, control, rejection and readback")
        control = records[1 if watch else -3][1]
        failed = records[-2][1]
        client = isinstance(failed, operator_trials.RejectedCall)
        if not client and type(failed) is not operator_trials.Rejection:
            raise ValueError("missing operator rejection")
        target = failed.subject
        key = target.role, target.operator
        if watch != (key in (("pipeline", "$changeStream"), ("pipeline", "$changeStreamSplitLargeEvent"))):
            raise ValueError("stream constraint requires closing the live control")
        if flags != (key == ("pipeline", "$rankFusion")):
            raise ValueError("fusion constraint requires an explicit flag check")
        service = (target.role == "pipeline" and target.operator in
                   ("$search", "$searchMeta", "$vectorSearch", "$listSearchIndexes"))
        if service != search or service and not getattr(control, "peer", ()):
            raise ValueError("search constraint requires a catalog lookup and a scripted exchange")
        if name != ("driver-" if client else "") + target.name or key not in forms:
            raise ValueError("unknown operator constraint")
        for item in (control, failed):
            events = list(commands(item))
            if (len(events) != 1 or events[0][2] in ("optionalC", "silent")
                    or (events[0][2] == "requiredC") != client
                    or key not in set(command(*events[0][:2]))):
                raise ValueError("operator absent from the control or rejection")
        verdicts = []
        for _, item, _ in records:
            expected = item.expect.fields["reply"] if client else item.expect
            kind = matrix.outcome(expected)
            if kind == "ok" and "writeErrors" in doc(expected):
                kind = "itemErrors"
            verdicts.append(kind)
        if (any(v != "ok" for v in verdicts[:-2]) or verdicts[-2] not in ("error", "itemErrors")
                or verdicts[-1] != "ok" or records[-1][1].command != "find"):
            raise ValueError("invalid operator rejection sequence")
        pairs[target][client] = verdicts[-2], all(verified for _, _, verified in records)

    groups = defaultdict(Counter)
    planned, partial, specific, witnessed = set(), set(), set(), set()
    gaps = []
    for target, pair in sorted(pairs.items(), key=lambda e: e[0].name):
        if set(pair) != {True, False} or pair[True][0] != pair[False][0]:
            raise ValueError("missing or inconsistent operator rejection pair")
        key = target.role, target.operator
        planned.add(key)
        if not (target.role == "expression" and target.condition == "sibling"):
            specific.add(key)
        row = groups[target.role]
        row["cases"] += 1
        row["commandErrors" if pair[False][0] == "error" else "itemErrors"] += 1
        raw, driver = pair[False][1], pair[True][1]
        row["passedRaw"] += raw
        row["passedC"] += driver
        row["passedBoth"] += raw and driver
        if raw and driver:
            witnessed.add(key)
        if not raw or not driver:
            partial.add(key)
            gaps.append({"history": target.name, "raw": raw, "driver": driver})
    for role, symbol in planned:
        groups[role]["forms"] += 1
        groups[role]["complete"] += (role, symbol) not in partial
    return {"roles": dict(sorted(groups.items())), "incomplete": gaps,
            "withoutPass": [f"{r} {k}" for r, k in sorted(planned - witnessed)],
            "rootPlacement": sorted(t.operator for t in pairs if t.role == "query" and t.condition == "root"),
            "documentGrammarOnly": [f"{r} {k}" for r, k in sorted(planned - specific)],
            "withoutPair": [f"{r} {k}" for r, k in sorted(forms.keys() - planned)]}


def audit(entries):
    """Score syntax at canonical public positions after reconciling every scheduled copy."""
    forms = sources_by_role()
    planned, passed = defaultdict(Counter), defaultdict(Counter)
    missed = {}
    named = defaultdict(list)
    for step, verified, site in entries:
        if (site["history"].removeprefix("driver-").startswith(operator_trials.PREFIX)
                or isinstance(step, (operator_trials.Rejection, operator_trials.RejectedCall))):
            named[site["history"]].append((site["step"], step, verified))
        for name, body, category in commands(step):
            if category == "optionalC":
                continue
            for key in sorted(set(command(name, body))):
                if key not in forms:
                    continue
                planned[key][category] += 1
                if verified:
                    passed[key][category] += 1
                else:
                    missed.setdefault((key, category), {**site, "command": name})

    groups = {}
    gaps = {}
    for key in sorted(forms):
        role, symbol = key
        row = groups.setdefault(role, Counter())
        row["total"] += 1
        for kind, expected, observed in (("ok", "plannedOK", "passedOK"),
                                         ("error", "plannedError", "passedError"),
                                         ("itemErrors", "plannedItemError", "passedItemError"),
                                         ("requiredC", "plannedC", "passedC")):
            row[expected] += bool(planned[key][kind])
            row[observed] += bool(passed[key][kind])
        row["both"] += bool(passed[key]["ok"] and passed[key]["requiredC"])
        if not (passed[key]["ok"] and passed[key]["requiredC"]) or passed[key] != planned[key]:
            gaps[f"{role} {symbol}"] = {
                "planned": dict(sorted(planned[key].items())),
                "passed": dict(sorted(passed[key].items())),
                "firstUncredited": {category: missed[key, category] for category in sorted(planned[key])
                                    if (key, category) in missed}}
    return {"roles": groups, "formsWithGaps": gaps, "constraints": constraint_evidence(named, forms)}
