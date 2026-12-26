"""Cross-reference release grammar, manual inputs and symbolic wire requests."""

from collections import Counter, defaultdict

from mongo80 import command_aliases, legacy_hello, prepared, replica, shard_analysis
from mongo80.terms import Bag, Bind, Contains, Elements, IfPresent, IndexSpecs, LastField, OneOf, OrderedDocument
from mongo80.terms import IndexFindings, Kind, LongFrequencies, Number
import command_arguments
import default_tables
import deployment_scope
import manual_results
import matrix
from release_idl import declarations, field_paths
import release_inputs
import reply_coverage
import sources
import write_concern_tables
import mode_tables


def present(doc, path):
    return any(True for _ in release_inputs.occurrences(doc, path))


def indexed_requests(paths, requests):
    """Keep all requests for each declared top-level key, in witness order."""
    buckets = {path.split(".", 1)[0].removesuffix("[]"): [] for path in paths}
    for entry in requests:
        for key in entry[0].request:
            if key in buckets:
                buckets[key].append(entry)
    return buckets


def indexed_replies(paths, requests):
    """Avoid visiting replies that cannot mention the first segment.

    Delegate wrapped choices and unusual roots to mention() without
    narrowing. A literal absence is itself an observation.
    """
    keys = {path.replace("[]", ".[]").split(".", 1)[0] for path in paths}
    buckets = {key: [] for key in keys if key and key != "{namespace}"}
    for entry in requests:
        pattern = entry[0].expect
        if type(pattern) is Contains:
            candidates = keys.intersection(pattern.fields)
            candidates.update(keys.intersection(pattern.absent))
        elif type(pattern) in (OrderedDocument, LastField):
            candidates = keys.intersection(pattern.fields)
        elif type(pattern) is dict:
            candidates = keys.intersection(pattern)
        else:
            # OneOf, Bind, IfPresent, arrays and special terms can
            # mention a key indirectly. Retain the entire predicate.
            candidates = buckets
        for key in candidates:
            if key in buckets:
                buckets[key].append(entry)
    return buckets


def inputs(paths, requests, documented, audit=None):
    by_path = defaultdict(list)
    for path, item in paths:
        by_path[path].append(item)
    candidates = indexed_requests(by_path, requests)
    for path, variants in sorted(by_path.items()):
        root, nested, _ = path.partition(".")
        hits = candidates[root.removesuffix("[]")]
        if nested:
            hits = [entry for entry in hits if present(entry[0].request, path)]
        results = Counter()
        successes = []
        for step, witness in hits:
            outcome = matrix.outcome(step.expect)
            results[outcome] += 1
            if outcome == "ok":
                successes.append(witness)
        status = "success" if results["ok"] else "other" if hits else "absent"
        item = {"path": path, "definitions": variants, "manualInput": path in documented,
                "status": status, "occurrences": len(hits), "outcomes": dict(sorted(results.items())),
                "internal": all(f["privatePath"] for f in variants)}
        if audit is not None:
            item["domain"] = audit.check(path, variants, hits)
        if hits:
            standard = [w for w in successes if type(w) is not dict or not w.get("internalHandshake")]
            if successes and not standard:
                item["internalHandshakeOnly"] = True
            if successes and all(type(w) is dict and w.get("profile") == replica.PRESET for w in successes):
                item["testCommandsOnly"] = True
            item["example"] = (standard or successes or [hits[0][1]])[0]
        yield item


# Index these by literal request path. A malformed value alone cannot stand
# for the designated release restriction. Require its own rule and outcome.
NON_SUCCESS = {
    ("applyOps", "preCondition"): ("removed", "replay.invalid"),
    **{("applyOps", field): ("transaction-metadata", "replay.reserved")
       for field in ("count", "partialTxn", "prepare")},
    ("create", "encryptedFields.eccCollection"): ("retired-cache", "qe.removed"),
    ("create", "temp"): ("internal-create", "declaration.invalid"),
    **{(name, name + suffix + field): ("parent-required", "child.selector")
       for name, suffix in (("endSessions", "[]."), ("killSessions", "[]."),
                            ("killAllSessionsByPattern", "[].lsid."))
       for field in ("txnNumber", "txnUUID")},
    **{("shutdown", field): ("clean-exit", "stop.options") for field in ("force", "timeoutSecs")},
}


def dispositions(name, items, requests):
    declared = {path: reason for (cmd, path), reason in NON_SUCCESS.items() if cmd == name}
    found = {row["path"] for row in items if row["status"] != "success"}
    if found != declared.keys():
        raise ValueError(f"review release inputs for {name} {sorted(found ^ declared.keys())}")
    for row in items:
        path = row["path"]
        if path not in declared:
            continue
        category, rule = declared[path]
        outcome = "exit" if category == "clean-exit" else "error"
        matches = [(s, site) for s, site in requests if rule in s.rules and present(s.request, path)
                   and matrix.outcome(s.expect) == outcome]
        if category == "internal-create":
            matches = [(s, site) for s, site in matches if type(s.request["temp"]) is bool]
            if {s.request["temp"] for s, site in matches} != {False, True}:
                raise ValueError("internal temp requires both Boolean client attempts")
        outcomes = {outcome}
        if category == "clean-exit":
            # An error on a malformed option may coexist with an exit.
            # It cannot substitute for the exit or for the other option.
            malformed = [s for s, site in requests if "option.operation_type" in s.rules
                         and s.invalid_type == path and present(s.request, path)
                         and matrix.outcome(s.expect) == "error"]
            if not malformed:
                raise ValueError(f"missing shutdown rejection for {path}")
            outcomes.add("error")
        if not matches or set(row["outcomes"]) != outcomes:
            raise ValueError(f"missing {outcome} for {name} {path} under {rule}")
        row.update(disposition=category, rule=rule, example=matches[0][1])


PRESENT, SOMETIMES, ABSENT = "required", "conditional", "forbidden"


def mention(pattern, segments):
    """Only explicit field predicates. Never infer coverage from an open object or a fixed array size."""
    if type(pattern) is IfPresent:
        use = mention(pattern.pattern, segments)
        return SOMETIMES if use == PRESENT else use
    if type(pattern) is OneOf:
        results = {mention(item, segments) for item in pattern.choices}
        if len(results) == 1:
            return results.pop()
        return SOMETIMES if PRESENT in results or SOMETIMES in results else None
    if type(pattern) is Bind:
        return mention(pattern.kind, segments)
    if type(pattern) is IndexSpecs:
        return mention(pattern.expected, segments)
    if not segments:
        return PRESENT
    if type(pattern) is LongFrequencies and segments in (("[]", "value"), ("[]", "frequency")):
        return PRESENT
    if segments[0] == "[]":
        if type(pattern) is IndexFindings:
            return mention(pattern.error, segments[1:])
        if type(pattern) is Bag:
            pattern = pattern.members
        if type(pattern) is list:
            members = {mention(item, segments[1:]) for item in pattern}
            if PRESENT in members:
                return PRESENT
            if SOMETIMES in members:
                return SOMETIMES
            return ABSENT if members == {ABSENT} else None
        if type(pattern) is Elements:
            generic = mention(pattern.member, segments[1:])
            specific = {mention(item, segments[1:]) for item in (pattern.first, pattern.some) if item is not None}
            nonempty = bool(pattern.minimum or specific)
            if PRESENT in specific or (nonempty and generic == PRESENT):
                return PRESENT
            if SOMETIMES in specific or generic in (PRESENT, SOMETIMES):
                return SOMETIMES
            return ABSENT if generic == ABSENT else None
        return None
    key = segments[0]
    if type(pattern) is Contains and len(segments) == 1 and key in pattern.absent:
        return ABSENT
    if type(pattern) in (Contains, OrderedDocument, LastField):
        pattern = pattern.fields
    if type(pattern) is dict and key == "{namespace}":
        # A top namespace is one literal document key, including its dot.
        # Count only fields of an explicitly named database and collection.
        uses = {mention(value, segments[1:]) for name, value in pattern.items()
                if type(name) is str and "." in name and all(name.split(".", 1))}
        return next((k for k in (PRESENT, SOMETIMES, ABSENT) if k in uses), None)
    if type(pattern) is dict and key in pattern:
        return mention(pattern[key], segments[1:])
    return None


def replies(paths, requests, *, generic=False):
    """A positive witness requires a field on every branch of a required successful response."""
    by_path = defaultdict(list)
    excluded = {}
    for path, item in paths:
        by_path[path].append(item)
    candidates = indexed_replies(by_path, requests)
    for path, variants in sorted(by_path.items()):
        segments = tuple(path.replace("[]", ".[]").split("."))
        counts, examples = Counter(), {}
        for step, witness in candidates.get(segments[0], requests):
            # hello reports the server's operating mode. A transaction
            # participant uses a different declaration with the same key.
            if generic and path == "readOnly" and step.command == "hello":
                continue
            use = mention(step.expect, segments)
            if use:
                kind = use if matrix.outcome(step.expect) == "ok" else "other"
                counts[kind] += 1
                examples.setdefault(kind, witness)
        status = next((k for k in (PRESENT, SOMETIMES, ABSENT, "other") if counts[k]), "unmentioned")
        row = {"path": path, "definitions": variants, "status": status, "occurrences": sum(counts.values()),
               "observations": dict(sorted(counts.items())), "internal": all(f["privatePath"] for f in variants)}
        if examples:
            row["example"] = examples[status]
        # The declaration is shared. A command can explicitly disallow
        # a whole alternative (e.g. find and the exchange cursor array).
        # Preserve zero child observations and identify the actual check.
        if status == ABSENT:
            excluded[path.replace("[]", ".[]")] = {"path": path, "example": examples[ABSENT]}
        if status == "unmentioned":
            for n in range(len(segments) - 1, 0, -1):
                parent = ".".join(segments[:n])
                if parent in excluded:
                    row.update(status="excluded", excludedBy=excluded[parent])
                    break
        yield row


def strict_api(record, listed, requests, totals):
    """Count the command separately from the options rejected on a listed command."""
    name = record["command"]
    declared = record.get("apiVersion")
    accepted = name in listed if declared is None else declared == "1"
    result = {"manual": listed.get(name), "declaration": declared, "v1": accepted}
    expected = "success" if accepted else "strictError"
    counts, sites = Counter(), {}
    for step, site in requests:
        body = step.request
        if (next(iter(body)) != name or body.get("apiVersion") != "1" or body.get("apiStrict") is not True):
            continue
        status = "other"
        if matrix.outcome(step.expect) == "ok":
            status = "success"
        elif (type(step.expect) is Contains and matrix.outcome(step.expect) == "error"
              and step.expect.fields.get("code") == Number(323, integral=True)
              and step.expect.fields.get("codeName") == "APIStrictError"):
            status = "strictError"
        counts[status] += 1
        sites.setdefault(status, site)
    scope = "listed" if name in listed else "additional" if accepted else "outside"
    totals[scope] += 1
    if expected in sites:
        totals[scope + "Checked"] += 1
    return {**result, "required": expected, "counts": dict(counts), "examples": sites,
            "checked": expected in sites}


def input_requests(plans, audit):
    """Capture symbolic scopes before each command for planning and validation."""
    requests = defaultdict(list)
    for plan in plans:
        internal = set()
        initial = {"member": Kind.STRING} if plan.profile in replica.SETUPS else {}
        scope = initial
        for index, step in enumerate(plan.steps, 1):
            if ("api" not in step.request and step.command != prepared.SETUP and
                    type(step) not in (legacy_hello.Greeting, shard_analysis.Analyze)):
                if step.reopen_before:
                    internal.clear()
                    scope = {**initial, **{k: scope[k] for k in step.preserve}}
                socket = (type(step), step.on_member, getattr(step, "via", None))
                if (step.command == "hello" and "internalClient" in step.request
                        and matrix.outcome(step.expect) == "ok" and not step.start_before):
                    internal.add(socket)
                site = {"history": plan.name, "step": index, "profile": plan.profile}
                if socket in internal and not step.start_before:
                    site["internalHandshake"] = True
                requests[step.command].append((step, site))
                scope = audit.bind(scope, step, site)
    return requests


def crosswalk(plans, entries, *, handles, include_generic=True):
    rows = sources.rows("declarations")
    types = {r["symbol"]: r for r in rows if "command" not in r}
    records = {r["command"]: r for r in rows if "command" in r}
    if len(records) + len(types) != len(rows) or records.keys() != {r["command"] for r in sources.rows("commands")}:
        raise ValueError("inconsistent command declaration inventory")
    audit = release_inputs.RequestAudit(types, handles)
    requests = input_requests(plans, audit)
    counts, stable = Counter(), []
    arguments = Counter()
    concerns = Counter()
    paths = Counter(success=0, other=0, absent=0)
    generic = paths.copy()
    aliases = {}
    generic_fields = types["GenericArguments"]
    all_requests = [item for items in requests.values() for item in items] if include_generic else []
    common = list(inputs(field_paths(generic_fields, types), all_requests, set(), audit)) if include_generic else []
    generic.update(item["status"] for item in common)
    response_counts = Counter()
    limits = Counter()
    common_replies = (list(replies(field_paths(types["GenericReplyFields"], types), all_requests, generic=True))
                      if include_generic else [])
    api = {r["symbol"]: f"{r['source']}#L{r['line']}" for r in sources.rows("stable")
           if r["role"] == "dbcommand" and r["v1"]}
    strict = Counter()
    for name, entry in entries.items():
        record = records[name]
        counts[record["kind"]] += 1
        if record.get("alias"):
            counts["aliases"] += 1
        spelling = record.get("alias") or ("shardcollection" if name == "shardCollection" else None)
        if spelling:
            if command_aliases.NAMES.get(spelling) != name:
                raise ValueError(f"command alias changed for {name}")
            witnesses = [site for s, site in requests[name] if type(s) is command_aliases.Alias
                         and next(iter(s.request)) == spelling and matrix.outcome(s.expect) == "ok"]
            aliases[spelling] = {"command": name, "source": "alias" if record.get("alias") else "request",
                                 "success": witnesses}
        if record.get("reply"):
            counts["replies"] += 1
        if "apiVersion" in record and (record["apiVersion"] == "1") != (name in api):
            stable.append(name)
        if len(requests[name]) != entry["rawOperations"]:
            raise ValueError(f"wrong wire selection for {name}")
        entry["deployments"] = deployment_scope.bind(name, entry["deployments"], requests[name], matrix.outcome)
        if first := command_arguments.inspect(record, entry, requests[name], audit, arguments):
            entry["firstArgument"] = first
            entry["strictAPI"] = strict_api(record, api, requests[name], strict)
            entry["writeConcern"] = write_concern_tables.inspect(entry["writeConcern"], requests[name], concerns)
        manual = {f["path"] for f in entry["fields"] if f["role"] == "option"}
        manual.update(f["path"] for f in entry.get("syntax", {}).get("inputs", []))
        items = list(inputs(declarations(record, types), requests[name], manual, audit))
        dispositions(name, items, requests[name])
        for item in items:
            if "disposition" in item:
                limits[item["disposition"]] += 1
            if item.get("testCommandsOnly"):
                paths["testCommandsOnly"] += 1
            paths[item["status"]] += 1
            if item["internal"]:
                paths["internal"] += 1
            if item.get("internalHandshakeOnly"):
                paths["internalHandshakeOnly"] += 1
            if not item["manualInput"]:
                paths["outsideManualInputs"] += 1
        reply = record.get("reply")
        fields = list(replies(field_paths(types[reply], types), requests[name])) if reply else []
        response_counts.update(item["status"] for item in fields)
        entry["release"] = {"declaration": record, "inputs": items, "replies": fields}
    results = manual_results.bind(entries, requests, mention)
    scopes = reply_coverage.bind(entries, requests, common_replies, mention, complete=include_generic)
    from dataclasses import asdict
    from mongo80.idl_callbacks import CALLBACKS
    from mongo80.idl_shapes import PARSERS
    return {"version": sources.ORIGINS["release"]["version"], "commands": dict(sorted(counts.items())),
            "customParsers": {k: asdict(row) for k, row in sorted(PARSERS.items())},
            "customValidators": {k: {"condition": row.condition, "evidence": row.evidence}
                                 for k, row in sorted(CALLBACKS.items())},
            "bsonInputs": dict(sorted(audit.totals.items())),
            "firstArguments": dict(sorted(arguments.items())),
            "writeConcern": dict(sorted(concerns.items())),
            "strictAPI": dict(sorted(strict.items())),
            "manualResults": results, "replyScope": scopes,
            "concernDefaults": default_tables.bind(entries, plans),
            "namedConcerns": mode_tables.bind(entries, plans),
            "apiDisagreement": sorted(stable), "types": dict(Counter(t["kind"] for t in types.values())),
            "inputs": dict(sorted(paths.items())), "generic": dict(sorted(generic.items())),
            "inputDispositions": dict(sorted(limits.items())),
            "genericInputs": common, "replies": dict(sorted(response_counts.items())),
            "genericReplyCounts": dict(sorted(Counter(item["status"] for item in common_replies).items())),
            "genericReplies": common_replies, "aliases": aliases}
