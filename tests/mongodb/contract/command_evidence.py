"""Join the public command inventory to the audited MongoDB schedule."""

from collections import Counter, defaultdict

from mongo80 import apm, crypt_commands, fields, legacy_hello, log_limits, prepared, shard_analysis, syntax
from mongo80.terms import IfPresent
import c_headers
import declaration_coverage as declarations
import ledger
import input_evidence
import reply_evidence
import matrix
import operator_usage
import option_evidence
import sources
import stable_fields
import stable_visibility
import stable_restrictions
import strict_fields


class Sites:
    """One credit per compiled step. Every scheduled copy must have passed."""

    def __init__(self, suites, local=()):
        self.programs = {}
        self.local_suites = set(local)
        self.local_results = {}
        self.suites = []
        self.copies = Counter()
        self.missed = set()
        for suite, plans in suites.items():
            self.suites.append(suite)
            for plan in plans:
                if plan.name in self.programs:
                    raise ValueError(f"duplicate public history {plan.name}")
                self.programs[plan.name] = suite, plan

    def record(self, suite, plan, limit, skipped):
        """Count the confirmed prefix except any failed comparisons within it."""
        if plan.name not in self.programs or self.programs[plan.name][0] != suite:
            # Additional setup belonging to a different schedule.
            return
        if (plan != self.programs[plan.name][1] or not 0 <= limit <= len(plan.steps)
                or any(not 1 <= n <= limit for n in skipped)):
            raise ValueError(f"inconsistent public schedule for {plan.name}")
        self.copies[plan.name] += 1
        for n in range(1, len(plan.steps) + 1):
            if n > limit or n in skipped:
                self.missed.add((plan.name, n))

    def entries(self):
        if self.programs.keys() != self.copies.keys():
            raise ValueError("missing public command evidence")
        for name, (suite, plan) in self.programs.items():
            for n, step in enumerate(plan.steps, 1):
                yield step, (name, n) not in self.missed, {
                    "suite": suite, "profile": plan.profile, "history": name, "step": n}

    def local(self, suite, plans, passed):
        if suite in self.local_suites:
            if suite in self.local_results or set(passed) - {p.name for p in plans}:
                raise ValueError(f"invalid local C results for {suite}")
            self.local_results[suite] = [(p, p.name in passed) for p in plans]

    def functions(self):
        """A private C program only earns credit when the entire program passes."""
        if self.local_suites != self.local_results.keys():
            raise ValueError("incomplete local C results")
        expected, confirmed = defaultdict(set), defaultdict(set)
        for step, verified, _ in self.entries():
            if "api" in step.request:
                if step.request["api"] in crypt_commands.CONTEXTS:
                    expected["linked"].add(step.request["api"])
                    if verified:
                        confirmed["linked"].add(step.request["api"])
                    continue
                expected["deployment"].add(step.request["api"])
                expected["callbacks"].update(apm.getters(step))
                if verified:
                    confirmed["deployment"].add(step.request["api"])
                    confirmed["callbacks"].update(apm.getters(step))
        for suite, results in self.local_results.items():
            for plan, verified in results:
                for step in plan.steps:
                    expected["local"].add(step.request["api"])
                    if verified:
                        confirmed["local"].add(step.request["api"])
                        confirmed[suite].add(step.request["api"])
        headers = {n for h in sources.rows("client") if h["via"] is not None for n in h["exports"]}
        time_calls = {r["name"] for r in sources.rows("bson_time")}
        vector_calls = {r["name"] for r in sources.rows("bson_vector_api")}
        prose_calls = {r["name"] for r in sources.rows("bson_prose_api")}
        corpus_calls = {r["name"] for r in sources.rows("bson_corpus_api")}
        bson = time_calls | vector_calls | prose_calls | corpus_calls
        installed = headers - c_headers.DECLARATION_ONLY.keys()
        deployed = expected["deployment"] | expected["callbacks"]
        if deployed - installed or expected["local"] - installed - bson:
            raise ValueError("unknown called C declaration")
        passed = confirmed["deployment"] | confirmed["callbacks"]

        def group(planned, actual):
            return {"planned": len(planned), "passed": len(planned & actual),
                    "uncredited": sorted(planned - actual)}

        return {"public": len(headers), "declarationOnly": sorted(c_headers.DECLARATION_ONLY),
                "deployment": group(deployed, passed),
                "callbackGetters": group(expected["callbacks"], confirmed["callbacks"]),
                "localOnly": group((expected["local"] & installed) - deployed, confirmed["local"]),
                "callable": group(installed, passed | confirmed["local"]),
                "libbsonTime": group(time_calls, confirmed["bson-time"]),
                "libbsonVectors": group(vector_calls, confirmed["bson-vectors"]),
                "libbsonProse": group(prose_calls, confirmed["bson-prose"]),
                "libbsonCorpus": group(corpus_calls, confirmed["bson-corpus"]),
                "libmongocrypt": group(expected["linked"], confirmed["linked"])}

    def outcomes(self):
        """Compile per-command evidence before joining individual fields."""
        commands = {row["command"]: row for row in sources.rows("commands")}
        pages = {name: {"scope": page["deployments"]["scope"]} for name, page in commands.items()}
        requests = defaultdict(list)
        sites = defaultdict(list)
        counts = Counter()
        passed = Counter()
        for step, verified, site in self.entries():
            if "api" in step.request:
                counts["calls"] += 1
                passed["calls"] += int(verified)
                for ordinal, event in enumerate(step.expect.fields["events"], 1):
                    optional = isinstance(event, IfPresent)
                    name = (event.pattern if optional else event)["name"]
                    if log_limits.control(step, name):
                        counts["negativeEvents"] += 1
                        passed["negativeEvents"] += int(verified)
                        continue
                    if step.command == "hello" and name in ("isMaster", "ismaster"):
                        name = "hello"
                    if optional:
                        counts["optionalEvents"] += 1
                        continue
                    events = pages[name].setdefault("requiredEvents", Counter())
                    events["passed" if verified else "uncredited"] += 1
                    if verified:
                        pages[name].setdefault("eventExample", {**site, "event": ordinal})
                    counts["requiredEvents"] += 1
                    passed["requiredEvents"] += int(verified)
                continue
            if type(step) in (legacy_hello.Greeting, shard_analysis.Analyze) or step.command == prepared.SETUP:
                counts["excluded"] += 1
                continue
            name = step.command
            if commands[name]["removed"]:
                raise ValueError(f"removed command {name} in public schedule")
            kind = matrix.outcome(step.expect)
            counts["raw"] += 1
            passed["raw"] += int(verified)
            requests[name].append((step, kind, verified))
            sites[name].append((step, {**site, "verified": verified}))
            page = pages[name]
            page.setdefault("planned", Counter())[kind] += 1
            if verified:
                page.setdefault("passed", Counter())[kind] += 1
                page.setdefault("profiles", {}).setdefault(site["profile"], Counter())[kind] += 1
                page.setdefault("example", {}).setdefault(kind, site)
        if any("planned" not in pages[name] for name, page in commands.items() if not page["removed"]):
            raise ValueError("active command without a scheduled request")
        active = [name for name, row in commands.items() if not row["removed"]]
        for group, label in ((counts, "planned"), (passed, "passed")):
            for role in ("ok", "error", "exit"):
                group[role + "Pages"] = sum(role in pages[name].get(label, {}) for name in active)
            group["bothPages"] = sum({"ok", "error"} <= pages[name].get(label, {}).keys() for name in active)
        return pages, counts, passed, requests, sites, len(active)

    def collect(self):
        pages, counts, passed, requests, sites, active = self.outcomes()
        plans = [p for _, p in self.programs.values()]
        bindings, conditions, options = paths(plans, pages, requests, sites)
        rows = sources.rows("declarations")
        excluded = strict_fields.validate(self.programs, rows, self.missed)
        stable = stable_fields.collect(self.programs, rows, self.missed)
        limits = stable_restrictions.validate(self.programs, rows, stable["sites"], self.missed)
        visibility = stable_visibility.validate(self.programs, rows, stable["sites"], self.missed)
        return {"suites": self.suites, "programs": len(plans), "active": active, "eventExamples": True,
                "extraCopies": self.copies.total() - len(plans),
                "planned": counts, "passed": passed, "paths": bindings, "commands": pages,
                "replyConditions": conditions, "optionEvidence": options,
                "inputEvidence": input_evidence.collect(self.programs, self.missed),
                "strictEvidence": excluded, "stableEvidence": stable, "stableRestrictions": limits,
                "stableVisibility": visibility,
                "operators": operator_usage.audit(self.entries()),
                "functions": self.functions()}


def classify(hits):
    """An input carried by a successful command may still have been ignored."""
    planned = any(positive for positive, _ in hits)
    if any(positive and passed for positive, passed in hits):
        return "passedPositive"
    if planned:
        return "missedPositive"
    if any(passed for _, passed in hits):
        return "passedOtherOnly"
    return "missedOtherOnly" if hits else "noSite"


def paths(plans, pages, requests, sites):
    """Count declared request paths, manual cells and required response fields."""
    records = list(sources.rows("declarations"))
    types = {row["symbol"]: row for row in records if "command" not in row}
    by_name = {row["command"]: row for row in records if "command" in row}
    _, manual = ledger.options(plans)
    if pages.keys() != by_name.keys() or pages.keys() != manual.keys():
        raise ValueError("inconsistent command inventories")
    totals = defaultdict(Counter)

    def record(command, family, path, hits):
        status = classify(hits)
        totals[family]["total"] += 1
        totals[family][status] += 1
        if status.endswith("Positive"):
            totals[family]["plannedPositive"] += 1
        if (status.startswith("missed") or status == "passedOtherOnly") and command != "*":
            missed = pages[command].setdefault(status, {})
            missed.setdefault(family, []).append(path)

    generic = declarations.field_paths(types["GenericArguments"], types)
    for path in sorted({p for p, _ in generic}):
        hits = [(outcome == "ok", verified) for group in requests.values() for step, outcome, verified in group
                if declarations.present(step.request, path)]
        record("*", "genericInputs", path, hits)

    for name, row in by_name.items():
        if manual[name]["rawOperations"] != len(requests[name]):
            raise ValueError(f"wrong raw count for {name}")
        for path in sorted({p for p, _ in declarations.declarations(row, types)}):
            hits = [(outcome == "ok", verified) for step, outcome, verified in requests[name]
                    if declarations.present(step.request, path)]
            record(name, "releaseInputs", path, hits)
        for item in manual[name]["fields"]:
            if item["role"] not in ("argument", "option"):
                continue
            path = item["path"]
            hits = [(outcome == "ok", verified) for step, outcome, verified in requests[name]
                    if step.invalid_type != path and not fields.omitted_find_document(step, path)
                    and fields.values(step.request, path)]
            family = "manualOptions" if item["role"] == "option" else "manualArguments"
            record(name, family, path, hits)
        for slot in manual[name].get("syntax", {}).get("inputs", []):
            if slot["form"] is not None:
                path = slot["path"]
                hits = [(outcome == "ok", verified) for step, outcome, verified in requests[name]
                        if list(syntax.values(step.request, path))]
                record(name, "manualSyntax", path, hits)
        for slot in manual[name].get("syntax", {}).get("alternate", []):
            path = slot["path"]
            hits = [(outcome == "ok" and slot["rule"] in step.rules, verified)
                    for step, outcome, verified in requests[name]
                    if path in step.request and syntax.accepts(slot["form"], step.request[path]) is True]
            record(name, "alternateSyntax", path, hits)
    replies, conditions = reply_evidence.collect(types, by_name, manual, sites, pages)
    return {**totals, **replies}, conditions, option_evidence.collect(manual, sites)
