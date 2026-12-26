"""Match expected find spans against a single client's scoped export."""

from collections import defaultdict
from functools import lru_cache

from mongo80 import trace_samples
from mongo80.terms import require


def snapshot(sample, client, checks):
    rows = sample["spans"]
    facts = trace_samples.measure("registered", sample)
    # Keep trace ids in memory only. Parent span ids are unique within a trace.
    roots, children = [], defaultdict(list)
    ids = {(s["trace"], s["id"]): i for i, s in enumerate(rows)}
    for i, row in enumerate(rows):
        if row["parent"] == "0" * 16:
            roots.append(i)
        else:
            parent = ids.get((row["trace"], row["parent"]))
            require(parent is not None, "unlinked trace parent")
            children[parent].append(i)
    pending = roots.copy()
    seen = set()
    while pending:
        index = pending.pop()
        require(index not in seen, "repeated span")
        seen.add(index)
        pending.extend(children[index])
    require(len(seen) == len(rows), "span parent cycle")

    def matches(check):
        allow = check.get("ignoreExtraSpans", False)
        require(type(allow) is bool and check["client"] == client, "registered span client and extra policy")

        def node(expected, index):
            row = rows[index]
            return (row["name"] == expected["name"] and all(
                key in row and type(row[key]) is type(value) and row[key] == value
                for key, value in expected["attributes"].items())
                and siblings(expected.get("nested", []), children[index]))

        def siblings(expected, group):
            if len(expected) > len(group) or not allow and len(expected) != len(group):
                return False

            @lru_cache(maxsize=None)
            def assign(pos, unused):
                if pos == len(expected):
                    return True
                return any(node(expected[pos], i) and assign(pos + 1, unused - {i}) for i in unused)

            return assign(0, frozenset(group))

        return siblings(check["spans"], roots)

    command = trace_samples.unique([s for s in rows if s.get("db.command.name") == "find"])
    return {"result": facts["result"], "commands": facts["commands"], "count": sample.get("count"),
            "captured": command.get("payload", False), "details": command.get("containsFind", False),
            "payloadOutsideCommand": any(s.get("payload") for s in rows if s is not command),
            "matches": [matches(check) for check in checks]}
