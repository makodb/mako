"""Observe only field presence after a successful check. No values enter the report."""

from collections import Counter, defaultdict

from mongo80 import fail_points, legacy_hello, reply_scope, shard_analysis
from mongo80.terms import Step
import matrix


def candidates():
    by_command = defaultdict(dict)
    for case in reply_scope.CASES:
        if case.status == "conditional":
            for command in case.commands:
                for path in case.paths:
                    if path in by_command[command]:
                        raise ValueError(f"ambiguous condition for {command}.{path}")
                    by_command[command][path] = case.source
    return dict(by_command)


CANDIDATES = candidates()


def selected(step):
    """Only primary predicates. No client, secondary interpretation or pending observations."""
    # Probes run on the independent failpoint connection lanes. A
    # disconnection predicate there has no BSON envelope to classify.
    if (not isinstance(step, Step) or type(step) in (legacy_hello.Greeting, shard_analysis.Analyze, fail_points.Probe)
            or step.command not in CANDIDATES or "api" in step.request):
        return ()
    from declaration_coverage import mention
    if matrix.outcome(step.expect) != "ok":
        return ()
    return tuple(path for path in CANDIDATES[step.command]
                 if mention(step.expect, tuple(path.replace("[]", ".[]").split("."))) == "conditional")


def sample(paths, reply):
    """Count returned fields and eligible parents separately, including empty queues."""
    for path in paths:
        *edges, leaf = path.split(".")
        parents = [reply]
        for edge in edges:
            if edge.endswith("[]"):
                parents = [child for parent in parents for child in parent[edge[:-2]]]
            else:
                parents = [parent[edge] for parent in parents]
        yield {"path": path, "parents": len(parents), "present": sum(leaf in obj for obj in parents)}


def site(history, n, step):
    return {"history": history, "step": n, "command": step.command}


def summarize(rows, expected):
    """Reconcile only confirmed steps. A conditional check never becomes a required field."""
    planned = Counter()
    minimum = {}
    for history, n, step in expected:
        for path in selected(step):
            key = (history, n, step.command, path)
            planned[key] += 1
            if step.command == "lockInfo":
                nonempty = ("reply.waiter" in step.rules or
                            "locks.held" in step.rules and ".granted[]" in path)
                minimum[key] = int(nonempty)
    summary = defaultdict(Counter)
    if type(rows) is not list:
        raise ValueError("missing optional reply observations")
    for row in rows:
        if (type(row) is not dict or set(row) != {"history", "step", "command", "path", "parents", "present"}
                or not all(type(row[k]) is str for k in ("history", "command", "path"))
                or not all(type(row[k]) is int for k in ("step", "parents", "present"))):
            raise ValueError("invalid optional reply observation")
        key = row["history"], row["step"], row["command"], row["path"]
        if planned[key] < 1:
            raise ValueError("unplanned optional reply observation")
        planned[key] -= 1
        count, hits = row["parents"], row["present"]
        if not 0 <= hits <= count:
            raise ValueError("invalid optional reply counts")
        if key in minimum:
            if count < minimum[key]:
                raise ValueError("missing lock queue entry")
        elif count != (2 if row["path"].startswith("cursors[].") else 1):
            raise ValueError("wrong optional reply parent count")
        owner = row["command"]
        source = CANDIDATES[owner][row["path"]]
        group = summary[source, owner, row["path"]]
        group.update(checks=1, empty=int(count == 0), parents=count, present=hits)
    if +planned:
        raise ValueError("missing optional reply observations")
    return [{"source": source, "command": command, "path": path, **counts}
            for (source, command, path), counts in sorted(summary.items())]
