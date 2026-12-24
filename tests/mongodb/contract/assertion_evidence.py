"""Connect audited Unified Test Format locations to complete reference selections."""

from collections import Counter, defaultdict
import hashlib
import json
from pathlib import Path
import subprocess


def require(condition, message):
    if not condition:
        raise ValueError(message)


def case_key(row):
    return row["suite"], row["testIndex"]


def witness(case, site):
    if site["status"] != "modeled":
        return None, None
    override = [key for key in ("observerHistory", "helperHistory", "serverHistory") if key in site]
    require(len(override) <= 1, "ambiguous assertion witness")
    if override:
        key, = override
        return key, site[key]
    return "history", case["history"]


def prepare(programs, assertions, conditional):
    """Pool callbacks, public helpers and server controls can have their own programs."""
    cases, required, gated = {}, set(), {}
    for row in conditional:
        key = case_key(row)
        require(key not in gated, "duplicate conditional case")
        gated[key] = row
    for row, entry in zip(programs, assertions, strict=True):
        key = case_key(row)
        require(key not in cases and key == case_key(entry), "misaligned assertion cases")
        items = []
        for site in entry["sites"]:
            link, name = witness(row, site)
            if name:
                required.add(name)
            items.append((site, link, name))
        condition = gated.pop(key, None)
        control = None
        if condition:
            require(not row.get("history") and row["gate"] == "conditional"
                    and all(s["status"] == "gated" for s, _, _ in items), "conditional case received credit")
            links = [k for k in ("explicitHistory", "controlHistory") if k in condition]
            require(len(links) < 2, "ambiguous conditional control")
            if links:
                kind, = links
                control = kind, condition[kind]
                required.add(control[1])
        cases[key] = row, items, condition, control
    require(not gated, "orphaned conditional case")
    return cases, required


def selected(groups, required):
    rows = []
    for (target, suite), plans in sorted(groups.items()):
        names = sorted({p.name for p in plans} & required)
        if names:
            rows.append({"target": target, "suite": suite, "histories": names})
    return rows


def index_results(report, links, required):
    """A full history match is evidence only for individually reviewed sites."""
    suites = {(s["target"], s["suite"]): s for s in report["suites"]}
    require(len(suites) == len(report["suites"]), "duplicate execution suite")
    index = defaultdict(list)
    seen = set()
    for group in links:
        key = group["target"], group["suite"]
        require(key not in seen and key in suites, "unexpected assertion selection")
        seen.add(key)
        results = suites[key]
        names = group["histories"]
        require(names and names == sorted(set(names)) and len(names) <= results["programs"],
                "invalid assertion selection")
        errors, independent, examples = defaultdict(list), defaultdict(list), defaultdict(list)
        for failure in results["failures"]:
            errors[failure["history"]].append(failure)
        for check in results.get("publishedChecks", []):
            if not check["matched"]:
                independent[check["history"]].append({"rule": check["rule"], "step": check["step"]})
        for example in results.get("publishedExamples", []):
            if not example["matched"]:
                examples[example["history"]].append((example["suite"], example["path"]))
        for name in names:
            failed = errors[name]
            blocked = name in results.get("blocked", [])
            isolated = []
            if (len(failed) == 1 and not blocked and not examples[name]
                    and "failedAssertionPaths" in failed[0]):
                require(key[0] == "mongodb" and failed[0]["type"] == "violation" and failed[0]["step"] == 1
                        and not failed[0].get("continued"), "isolation requires one failed observer program")
                isolated = failed[0]["failedAssertionPaths"]
                require(isolated and len(set(isolated)) == len(isolated), "empty or repeated failed assertion")
            state = ("blocked" if blocked else "isolated" if isolated else "failed" if failed else
                     "example-difference" if examples[name] else "matched")
            index[name].append({"target": key[0], "suite": key[1], "program": state,
                                **({"failedPaths": isolated} if isolated else {}),
                                **({"independentDifferences": independent[name]} if independent[name] else {})})
    require(index.keys() == required, "missing or extra assertion witnesses")
    return index


def classify(results, path=None):
    """A generic failure leaves the associated assertions without individual verdicts."""
    if path and any(path in row.get("failedPaths", ()) for row in results):
        return "different"
    if all(r["program"] == "matched" or path and r["program"] == "isolated" for r in results):
        return "matched"
    return "unconfirmed"


def collect(cases, required, report, links, *, lookup=None):
    index = index_results(report, links, required)
    total, control_counts, gates = Counter(), Counter(), Counter()
    by_family, by_kind, by_link = defaultdict(Counter), defaultdict(Counter), defaultdict(Counter)
    different, control_results, case_outcomes = [], defaultdict(Counter), Counter()
    checked_paths = set()
    detail = None
    for key, (row, items, condition, control) in cases.items():
        suite, number = key
        control_result = None
        if condition:
            name = control[1] if control else None
            kind = control[0] if control else "none"
            state = classify(index[name]) if name else "unavailable"
            control_counts[kind] += 1
            control_results[kind][state] += 1
            control_result = {"requires": condition["requires"], "check": kind, "status": state}
            if name:
                control_result.update(history=name, evidence=index[name])
        sites, verdicts = [], set()
        for site, link, name in items:
            path = site["path"]
            status = site["status"]
            if status == "modeled":
                status = classify(index[name], path)
                verdicts.add(status)
                by_link[link][status] += 1
                if status == "different":
                    require((name, path) not in checked_paths, "ambiguous failed assertion")
                    checked_paths.add((name, path))
                if status != "matched":
                    different.append({"suite": suite, "testIndex": number, "path": path,
                                      "history": name, "verdict": status})
            elif status == "gated":
                gates[row["gate"]] += 1
            else:
                require(status in ("ignored", "open", "partial"), "unknown site status")
            if lookup == key:
                item = {**site, "verdict": status}
                if name:
                    item.update(witness=name, evidence=index[name])
                sites.append(item)
            total[status] += 1
            by_kind[site["kind"]][status] += 1
            by_family[suite.split("/")[0]][status] += 1
        outcome = ("different" if "different" in verdicts else "unconfirmed" if "unconfirmed" in verdicts
                   else "matched" if verdicts else "noModeledSites")
        case_outcomes[outcome] += 1
        if lookup == key:
            detail = {"suite": suite, "testIndex": number, "gate": row["gate"], "lines": row["lines"],
                      "modeledSites": outcome, "sites": sites}
            if control_result:
                detail["separateControl"] = control_result
    all_failed = {(name, path) for name, results in index.items() for result in results
                  for path in result.get("failedPaths", ())}
    require(all_failed == checked_paths, "unaccounted published assertion mismatch")
    if lookup is not None:
        require(detail is not None, "unknown published case")
        return detail
    return {"witnessHistories": len(index), "selections": links, "siteCounts": dict(total),
            "casesByModeledSites": dict(case_outcomes), "byKind": dict(by_kind), "byFamily": dict(by_family),
            "byWitness": dict(by_link), "gatedSites": dict(gates), "conditionalCases": dict(control_counts),
            "separateControls": dict(control_results), "unmatchedSites": different}


def publish(report, groups):
    import sources
    rows = [sources.rows(name) for name in ("unified", "assertions", "conditional")]
    cases, required = prepare(*rows)
    return collect(cases, required, report, selected(groups, required))


def unique(items):
    row = {}
    for k, v in items:
        require(k not in row, "duplicate evidence field")
        row[k] = v
    return row


def read_inventory(commit, files, tables=("unified", "assertions", "conditional")):
    import reference_findings as refs
    checksums = {name: digest for digest, name in (s.split("  ", 1)
                  for s in files["inventory.sha256"].decode().splitlines())}
    for name in tables:
        path = "inventory/" + name + ".jsonl"
        data = subprocess.check_output(["git", "show", f"{commit}:{refs.PREFIX}{path}"], cwd=refs.ROOT)
        require(hashlib.sha256(data).hexdigest() == checksums[path], "changed " + name + " inventory")
        yield [json.loads(line, object_pairs_hook=unique) for line in data.splitlines()]


def inspect(report, revision, lookup=None):
    """Resolve a stored report against Git objects without executing code from that revision."""
    import reference_findings as refs
    commit, files = refs.revision_files(revision)
    names, _, _ = refs.specification(files, report)
    require(report["format"] == "mongodb-reference-audit-v1" and "assertionEvidence" in report,
            "audit predates assertion evidence or has the wrong format")
    cases, required = prepare(*read_inventory(commit, files))
    require(required <= names, "unregistered history in assertion inventory")
    expected = report["assertionEvidence"]
    links = expected["selections"]
    actual = collect(cases, required, report, links)
    require(json.dumps(expected, sort_keys=True) == json.dumps(actual, sort_keys=True),
            "published assertion counts or paths changed")
    if lookup is None:
        result = {k: v for k, v in actual.items() if k != "selections"}
    else:
        result = collect(cases, required, report, links, lookup=lookup)
    return {"revision": commit, "contract": report["specSHA256"], **result}


def main(argv=None):
    import argparse
    import tarfile
    parser = argparse.ArgumentParser(description="Look up published assertions in a reconciled reference report.")
    parser.add_argument("audit", type=Path)
    parser.add_argument("--revision", required=True, help="immutable specification commit")
    parser.add_argument("--upstream", help="one source file relative to the C driver tests/json directory and #index")
    args = parser.parse_args(argv)
    try:
        lookup = None
        if args.upstream is not None:
            path, _, number = args.upstream.rpartition("#")
            require(path.endswith(".json") and number.isdecimal(), "expected a file.json#number selector")
            lookup = path, int(number)
        data = args.audit.read_bytes()
        result = inspect(json.loads(data, object_pairs_hook=unique), args.revision, lookup)
        result["auditSHA256"] = hashlib.sha256(data).hexdigest()
        print(json.dumps(result, sort_keys=True, indent=2))
    except (OSError, TypeError, KeyError, ValueError, subprocess.CalledProcessError, tarfile.TarError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
