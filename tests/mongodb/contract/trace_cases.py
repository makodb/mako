"""Associate numbered trace assertions with projections or their actual prerequisite."""

import re


def numbered(docs):
    from mongo80 import trace_prose as model
    text = docs[model.SOURCE].splitlines()
    titles = [(line, int(m[1]), m[2]) for line, raw in enumerate(text, 1)
              if (m := re.fullmatch(r"\*Test (\d+): (.+)\*", raw))]
    if [n for _, n, _ in titles] != list(range(1, 16)):
        raise ValueError("review changed OpenTelemetry prose")
    programs = model.histories()
    rows = []
    for first, n, title in titles:
        last = next((i for i in range(first + 1, len(text) + 1)
                     if text[i - 1].startswith(("*Test ", "#### "))), len(text) + 1) - 1
        while not text[last - 1]:
            last -= 1
        row = {"source": model.SOURCE, "first": first, "last": last, "case": n, "heading": title,
               "histories": [p.name for p in programs if p.index == n]}
        if n in (7, 8, 9):
            row.update(requires="MongoDB 9.0+, maxWireVersion >= 29, OTEL_TRACE_DIR and a server file exporter",
                       gate=[119, 145], profile="outside-8.0")
        elif n in (14, 15):
            row.update(requires="Driver-managed output with tracing" +
                       (" and an application-supplied log callback" if n == 15 else ""),
                       profile="managed-logging")
            if n == 14:
                row.update(controls=["client.log_pair", "client.selection_chosen", "client.selection_tags"],
                           scope="Tracing off, C command and server selection messages only")
        elif row["histories"]:
            row.update(profile="java-sync")
        else:
            raise ValueError("missing tracing observer")
        rows.append(row)
    return rows
