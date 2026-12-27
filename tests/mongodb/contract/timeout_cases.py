"""Read the unavailable seed cases with the source options in URI order."""

import json
import re


PROSE = "drivers/client-side-operations-timeout/tests/README.md"


def unavailable(docs):
    from mongo80 import timeout_prose
    text = docs[PROSE]
    start = text.index("### 8. Server Selection")
    section = text[start:text.index("#### timeoutMS honored for connection", start)]
    matches = list(re.finditer(r"`(mongodb://invalid/\?[^\s`]+)`", section))
    if section.count("after no more than 15ms") != 4:
        raise ValueError("review server selection deadline")
    rows = []
    for i, (p, match) in enumerate(zip(timeout_prose.selection(), matches, strict=True), 1):
        step, = p.steps
        if match[1] != step.request["invalidURI"] or step.expect["elapsedUS"].high != 15000:
            raise ValueError("review unavailable seed")
        line = text.count("\n", 0, start + match.start()) + 1
        rows.append({"source": PROSE, "first": line, "last": line, "case": i, "uri": match[1]})
    return rows


def gridfs(docs):
    from mongo80 import timeout_gridfs
    text = docs[PROSE]
    start = text.index("### 6. GridFS")
    section = text[start:text.index("### 8. Server Selection", start)]
    if section.count("timeoutMS=150") != 3 or section.count("fail with a timeout error") != 3:
        raise ValueError("review GridFS timeout examples")
    rows = []
    for code in re.finditer(r"```javascript\n(.*?)```", section, re.S):
        raw = code[1]
        value = json.loads(re.sub(r"^(\s*)(\w+):", r'\1"\2":', raw, flags=re.M)
                           .replace("{ times: 1 }", '{"times": 1}'))
        field = "install" if "configureFailPoint" in value else "file"
        line = text.count("\n", 0, start + code.start(1)) + 1
        rows.append({"source": PROSE, "first": line, "last": line + raw.strip().count("\n"), field: value})
    profile = timeout_gridfs.PROFILES[0]
    for row, action, key in zip(rows, ("close", "abort", "read", "read"),
                                ("install", "install", "file", "install"), strict=True):
        step, = timeout_gridfs.history(profile, action).steps
        if row.get(key) != step.request[key] or step.request["timeoutMS"] != 150:
            raise ValueError("review GridFS document or delay")
    return rows


def programs():
    from mongo80 import timeout_auth as auth
    from mongo80 import timeout_gridfs as grid, timeout_prose as ops
    from mongo80 import timeout_streams as streams, timeout_tailable as tails
    from mongo80 import timeout_transactions as sessions, timeout_vault as vault

    result = {i: [] for i in range(1, 12)}
    for p in ops.histories():
        result[8 if p.suite == ops.SELECTION else p.index].append(p)
    for p in auth.histories():
        result[4 if p.index < 2 else 8].append(p)
    result[3].extend(vault.histories())
    result[5].extend(p for p in tails.histories() if p.steps[0].request["mode"] == "ordinary")
    result[5].extend(p for p in streams.histories() if p.steps[0].request["action"] == "block")
    for p in (*grid.histories(), *sessions.histories()):
        if p.suite != grid.SUITE or "idleMS" not in p.steps[0].request:
            result[p.index].append(p)
    return result


def numbered(docs):
    text = docs[PROSE]
    lines = text.splitlines()
    limit = lines.index("## Unit Tests")
    headings = [(i, re.fullmatch(r"### (\d+)\. (.+)", line))
                for i, line in enumerate(lines[:limit]) if line.startswith("### ")]
    entries = []
    seen = set()
    for (start, heading), (num, plans) in zip(headings, programs().items(), strict=True):
        if not heading or int(heading[1]) != num:
            raise ValueError("review timeout prose numbering")
        stop = headings[num][0] if num < len(headings) else limit
        row = {"source": PROSE, "case": num, "heading": heading[2], "first": start + 1, "last": stop,
               "suites": sorted({p.suite for p in plans}), "histories": [p.name for p in plans]}
        if num == 2:
            section = "\n".join(lines[start:stop])
            uri, = re.findall(r"`(mongodb://localhost:23000/\?timeoutMS=1000)`", section)
            if "mongocryptd" not in section or "did not contain a `maxTimeMS`" not in section or plans:
                raise ValueError("review mongocryptd prerequisite")
            row.update(requires="mongocryptd", uri=uri, database="admin",
                       command={"ping": 1}, absent=["maxTimeMS"])
        elif not plans:
            raise ValueError("missing timeout prose history")
        for p in plans:
            if p.name in seen:
                raise ValueError("repeated timeout witness " + p.name)
            seen.add(p.name)
        entries.append(row)
    return entries
