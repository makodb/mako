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
