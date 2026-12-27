"""Reconcile unified test guards, locally exercised assertions and gated sites."""

from collections import Counter

from mongo80.unified_environment import Environment
import sources
import unified


def branches(row, name):
    result = []
    for guard in row.get(name, [{}]):
        unified.project_requirement(guard)
        need = guard.get("csfle")
        minimum = None
        if type(need) is dict:
            minimum = unified.version(need["minLibmongocryptVersion"])
            need = True
        result.append((guard.get("serverless", "allow"), need, minimum))
    return result


def projection(row, local):
    file, test = (branches(row, k) for k in ("fileRequirements", "testRequirements"))
    community = local.accepts(file, test, check_csfle=False)
    hosted = Environment(serverless=True).accepts(file, test, check_csfle=False)
    enabled = local.accepts(file, test)
    return community, hosted, enabled


def dependency(row, enabled):
    gate = row["gate"]
    if gate != "conditional":
        return gate
    if not enabled:
        return "CSFLE local controls" if row.get("history") else "CSFLE gated"
    keys = {k for field in ("fileRequirements", "testRequirements") for g in row.get(field, []) for k in g}
    if row["topologies"] == ["load-balanced"]:
        return "Load balanced with authentication" if "auth" in keys else "Load balanced"
    if "authMechanism" in keys:
        return "Authentication mechanism"
    if "auth" in keys:
        return "Authentication enabled"
    if "serverParameters" in keys:
        return "Server parameters"
    raise ValueError("unclassified conditional case")


def requires(row):
    clauses = set(row["requires"])
    analyzer = "automaticQueryAnalysis" in clauses
    service = any(p.partition(":")[0] in ("aws", "azure", "gcp", "kmip") for p in clauses)
    if "awsKmsOptions" in clauses:
        if service or not analyzer:
            raise ValueError("unexpected AWS option control")
        return "Analysis and AWS options"
    if service:
        return "Analysis and provider" if analyzer else "Provider"
    return "Analysis" if analyzer else "Neither listed"


def key(row):
    return row["suite"], row["testIndex"]


def index(rows):
    result = {}
    for row in rows:
        if key(row) in result:
            raise ValueError("duplicate unified index key")
        result[key(row)] = row
    return result


def audit(rows, assertions, conditional):
    cases, sites, controls = map(index, (rows, assertions, conditional))
    if cases.keys() != sites.keys() or controls.keys() - cases.keys():
        raise ValueError("inconsistent unified indexes")
    totals, gates, needs = Counter(), {}, {}
    for name, row in cases.items():
        community, hosted, enabled = projection(row, Environment())
        if not community:
            raise ValueError("review a serverless-only case before including it")
        state = dependency(row, enabled)
        counts = Counter(s["status"] for s in sites[name]["sites"])
        if counts.keys() - {"modeled", "gated", "ignored"}:
            raise ValueError("unreviewed site")
        if (state == "CSFLE gated") != (name in controls):
            raise ValueError("conditional environment and control disagree")
        if (counts["modeled"] and not row.get("history") or counts["gated"] and row.get("history")
                or not enabled and row["gate"] == "candidate"):
            raise ValueError("site and declared environment disagree")
        counts["cases"] += 1
        counts["linked"] += int(bool(row.get("history")))
        counts["forbid"] += int(not hosted)
        counts["runnerSkip"] += int("runnerSkipLine" in row)
        gates.setdefault(state, Counter()).update(counts)
        totals.update(counts)
        if name in controls:
            needs.setdefault(requires(controls[name]), Counter()).update(counts)
    return gates, totals, needs


def inventory():
    return audit(*(sources.rows(name) for name in ("unified", "assertions", "conditional")))


def tables():
    gates, totals, needs = inventory()
    columns = ("cases", "linked", "modeled", "gated", "ignored", "forbid", "runnerSkip")
    yield "| Environment | Cases | Linked | Modeled | Gated | Ignored | Exclude Serverless | C exclusions |"
    yield "|---|" + "---:|" * len(columns)
    for name, record in [*sorted(gates.items()), ("Total", totals)]:
        yield "| " + name + " | " + " | ".join(f"{record[c]:,}" for c in columns) + " |"
    yield ""
    yield "| Declared dependencies of gated CSFLE controls | Cases | Gated sites |"
    yield "|---|---:|---:|"
    for name, record in sorted(needs.items()):
        yield f"| {name} | {record['cases']:,} | {record['gated']:,} |"


if __name__ == "__main__":
    print("\n".join(tables()))
