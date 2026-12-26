"""Extract each pinned CMAP schedule and its ordered event and error assertions."""

import json
from collections import Counter

from mongo80 import cmap_scripts as model


def rows(docs):
    programs = []
    for source in sorted(docs):
        if not source.startswith(model.PATH) or not source.endswith(".json"):
            continue
        data = json.loads(docs[source])
        gates = data.get("runOn", [])
        if (data.get("version") != 1 or set(data) - {"version", "style", "description", "runOn",
                "failPoint", "poolOptions", "operations", "ignore", "error", "events"}
                or gates not in ([], [{"minServerVersion": "4.4.0"}], [{"minServerVersion": "4.9.0"}])):
            raise ValueError("unreviewed CMAP fixture version or gate")
        row = {"source": source, "style": data["style"], "runOn": gates, "poolOptions": data.get("poolOptions", {}),
               "operations": data["operations"], "ignore": data.get("ignore", []), "events": data["events"]}
        for field in ("error", "failPoint"):
            if field in data:
                row[field] = data[field]
        model.history(row)
        programs.append(row)
    if (Counter(p["style"] for p in programs) != {"unit": 26, "integration": 7}
            or len({model.name(p["source"]) for p in programs}) != len(programs)
            or sum(len(p["operations"]) for p in programs) != 212 or sum(len(p["events"]) for p in programs) != 168):
        raise ValueError("incomplete published CMAP schedules")
    return programs
