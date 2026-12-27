"""Locate the pinned driver documents, explicit prose test sections and RFC terms."""

from collections import Counter, defaultdict
import hashlib
import posixpath
import re


# Sorted paths relative to source/, one newline per blob in the Git tree.
REVISION = "49d9ac24315a5d4b3d0ab367bdc42b4374dd5e6d"
TREE = "1c4d8c834f359970026447aaccb70dbd5003e0a48cd981f23e6db9a7557ead5e"
TERMS = re.compile(r"\b(?:MUST|SHALL|SHOULD|MAY|REQUIRED|RECOMMENDED|OPTIONAL)\b")
HEADER = re.compile(r"^(#{1,6})\s+(.+)")
PROSE = re.compile(r"\bprose tests?\b", re.I)
PLAN = re.compile(r"\btest(?:ing)? plans?\b", re.I)
LINK = re.compile(r"\]\(((?![a-z]+:)[^ )#]+\.md)(?=[ )#])|`([\w.-]+\.md)`")
HISTORY = re.compile(r"^(?:change *log|version history|revision history|changes)\b", re.I)
NON_INTERFACE = {
    "index.md": "index", "index.rst": "index", "requirements.txt": "tooling",
    "driver-bulk-update.rst": "deprecated",
    "driver-mantras.md": "guidance",
    "benchmarking/benchmarking.md": "benchmark",
    "benchmarking/odm-benchmarking.md": "benchmark",
    "client-side-encryption/tests/benchmarks.md": "benchmark",
    "atlas-sfp-testing/atlas-sfp-testing.md": "infrastructure",
    "faas-automated-testing/faas-automated-testing.md": "infrastructure",
    "serverless-testing/README.md": "infrastructure",
}


def locate(path, text, names):
    if path in NON_INTERFACE:
        return {"kind": NON_INTERFACE[path]}
    if path.endswith(".rst"):
        # The original DBRef notice points at a directory absent at this revision.
        if "converted to Markdown" not in text:
            raise ValueError("unrecognized driver notice " + path)
        target, = re.findall(r"<([^<>]+\.md)>", text)
        link = posixpath.normpath(posixpath.join(posixpath.dirname(path), target))
        actual = link if link in names else {"bson-dbref/dbref.md": "dbref/dbref.md"}.get(link)
        if actual not in names:
            raise ValueError("missing driver source " + link)
        return {"kind": "redirect", "link": "drivers/" + link, "target": "drivers/" + actual}
    tests = "/tests/" in path or path.endswith("-tests.md")
    return {"kind": "tests" if tests else "specification"}


def scan(text):
    lines = text.splitlines()
    headings, markers, fenced, links = [], [], [], []
    fence, history = None, 0
    for i, line in enumerate(lines, 1):
        if fence:
            if re.fullmatch(re.escape(fence) + re.escape(fence[0]) + r"*\s*", line.strip()):
                fence = None
            elif not history and TERMS.search(line):
                fenced.append(i)
            continue
        if m := re.match(r"^\s*(`{3,}|~{3,})", line):
            fence = m[1]
            continue
        if m := HEADER.match(line):
            level, title = len(m[1]), m[2]
            if history and level <= history:
                history = 0
            if not history and HISTORY.search(title):
                history = level
            headings.append((i, level, title, bool(history)))
        elif not history:
            if TERMS.search(line):
                markers.append(i)
            links.extend((i, m[1] or m[2]) for m in LINK.finditer(line))
    prose, plans = [], []
    for j, (i, level, title, history) in enumerate(headings):
        if history or not (PROSE.search(title) or PLAN.search(title)):
            continue
        stop = next((line for line, depth, _, _ in headings[j+1:] if depth <= level), len(lines) + 1)
        if PROSE.search(title):
            prose.append([i, stop - 1])
        if PLAN.search(title):
            # Some plans are document titles and have a subordinate change log.
            end = next((line for line, _, _, old in headings[j+1:] if old and line < stop), stop)
            plans.append({"lines": [i, end - 1], "links": sorted({link for line, link in links if i < line < end})})
    return {"modalLines": markers, "fencedModalLines": fenced, "prose": prose, "testPlans": plans}


def inventory(docs, origin):
    if origin != {"repository": "mongodb/specifications", "revision": REVISION, "root": "source"}:
        raise ValueError("reconcile driver specification source tree")
    files = {p[8:]: body for p, body in docs.items()
             if p.startswith("drivers/") and p.endswith((".md", ".rst", ".txt"))}
    digest = hashlib.sha256("".join(name + "\n" for name in sorted(files)).encode()).hexdigest()
    if digest != TREE:
        raise ValueError("incomplete driver specification source tree")
    result = []
    for name, body in sorted(files.items()):
        item = locate(name, body, files)
        row = {"source": "drivers/" + name, **item}
        if name.endswith(".md") or item["kind"] == "deprecated":
            row.update(scan(body))
            for plan in row["testPlans"]:
                targets = {posixpath.normpath(posixpath.join(posixpath.dirname(name), link))
                           for link in plan["links"]}
                if not targets <= files.keys():
                    raise ValueError(f"unknown test plan target in {name}: {targets - files.keys()}")
                plan["links"] = sorted("drivers/" + link for link in targets)
        result.append(row)
    return result


def summarize(rows, rules):
    import driver_plans
    # Direct line overlap is a research aid. It does not quantify the requirements
    # within a sentence or decide whether a cited rule implements them.
    refs = defaultdict(list)
    for key, rule in rules.items():
        for ref in rule["evidence"]:
            m = re.fullmatch(r"(drivers/[^#]+)#L(\d+)(?:-L(\d+))?", ref)
            if m:
                refs[m[1]].append((int(m[2]), int(m[3] or m[2]), key))
    result = {"documents": dict(sorted(Counter(r["kind"] for r in rows).items())), "files": []}
    for row in rows:
        if "modalLines" not in row:
            continue
        path = row["source"]
        citations = refs[path]
        markers = row["modalLines"]
        missing = [i for i in markers if not any(start <= i <= end for start, end, _ in citations)]
        sections = []
        for first, last in row["prose"]:
            keys = {k for a, b, k in citations if a <= last and b >= first}
            sections.append({"lines": [first, last], "rules": sorted(keys)})
        result["files"].append({"source": path, "kind": row["kind"], "modalLines": len(markers),
                                "uncited": missing, "prose": sections, "rules": len({k for _, _, k in citations})})
    result["testPlans"] = driver_plans.reconcile(rows, rules, refs)
    return result


def markdown(summary):
    import driver_plans
    files = summary["files"]
    kinds = summary["documents"]
    sections = [s for file in files for s in file["prose"]]
    with_rules = sum(bool(s["rules"]) for s in sections)
    markers = sum(file["modalLines"] for file in files)
    uncited = sum(len(file["uncited"]) for file in files)
    yield "## Driver specification sources"
    yield ""
    yield (f"The [document inventory](inventory/driver_scope.jsonl) contains {sum(kinds.values())} text files, "
           f"including {kinds['redirect']} conversion notices. {with_rules} of {len(sections)} explicit "
           f"prose test sections intersect a rule citation. Of {markers:,} lines with uppercase modal terms, "
           f"{uncited:,} have no direct citation in the rule registry. "
           "These are [source locations](README.md#driver-specification-sources). "
           "Neither a citation nor an uncited line establishes a verdict.")
    yield ""
    yield "Explicit prose test sections appear below. The count is the number of distinct rules citing any line of that section."
    yield ""
    yield "| Source section | Rules |"
    yield "|---|---:|"
    for file in files:
        for section in file["prose"]:
            a, b = section["lines"]
            name = file["source"].removeprefix("drivers/")
            url = f"https://github.com/mongodb/specifications/blob/{REVISION}/source/{name}#L{a}-L{b}"
            yield f"| [{name} lines {a}–{b}]({url}) | {len(section['rules'])} |"
    yield ""
    yield from driver_plans.markdown(REVISION, summary["testPlans"])
