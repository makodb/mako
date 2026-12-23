"""Resolve the scope of result tables before counting reply predicates."""

from collections import Counter

import matrix


def targets(name, row):
    """Yield (wire command, path). Some manual rows describe more than one field."""
    path = row["path"]
    if name == "removeShard" and path in ("pendingRangeDeletions", "firstNonEmptyCollection"):
        # removeShard.txt lines 248-252 describe the separate config-shard transition.
        yield "transitionToDedicatedConfigServer", path
        return
    if name == "lockInfo":
        for queue in ("granted", "pending"):
            yield name, f"lockInfo[].{queue}[].{path}"
        return
    if name == "replSetGetConfig" and path == "operationTime":
        # Both keys share one cell (lines 228-229).
        yield name, "$clusterTime"
    if name == "bulkWrite":
        path = path.replace("cursor.firstBatch.", "cursor.firstBatch[].")
    if name == "findAndModify" and path in ("n", "updatedExisting", "upserted"):
        path = "lastErrorObject." + path
    scope = {"listCollections": "cursor.firstBatch[].", "listIndexes": "cursor.",
             "listShards": "shards[].", "removeShard": "remaining.",
             "replSetGetStatus": "initialSyncStatus.initialSyncAttempts[].", "top": "totals.{namespace}."}
    yield name, scope.get(name, "") + path


def inspect(command, path, requests, mention):
    segments = tuple(path.replace("[]", ".[]").split("."))
    counts, examples = Counter(), {}
    for step, site in requests:
        for predicate, phase in ((step.expect, ""), (step.pending, "pending.")):
            if predicate is None:
                continue
            use = mention(predicate, segments)
            if use is None:
                continue
            if not phase and matrix.outcome(predicate) != "ok":
                phase = "other."
            key = phase + use
            counts[key] += 1
            examples.setdefault(key, site)
    # A pending result may never occur. Even a mandatory field on that
    # branch cannot be counted as necessary on a successful invocation.
    status = next((k for k in ("required", "conditional", "forbidden") if counts[k]), None)
    if status is None:
        status = ("pending" if any(k.startswith("pending.") for k in counts)
                  else "other" if counts else "unmentioned")
    return {"command": command, "path": path, "status": status,
            "observations": dict(sorted(counts.items())), "examples": examples}


def bind(entries, requests, mention):
    counts = Counter()
    for name, entry in entries.items():
        for row in entry["fields"]:
            if row["role"] != "result":
                continue
            counts["rows"] += 1
            row.setdefault("evidence", [f"manual/reference/command/{name}.txt#L{row['line']}"])
            checks = [inspect(cmd, path, requests.get(cmd, ()), mention) for cmd, path in targets(name, row)]
            row["replyBindings"] = checks
            counts.update(r["status"] for r in checks)
    return dict(sorted(counts.items()))
