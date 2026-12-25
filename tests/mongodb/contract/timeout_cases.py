"""Read the unavailable seed cases with the source options in URI order."""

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
