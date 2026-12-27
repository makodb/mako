"""Record transaction decisions only after the exact wire predicates pass."""

from collections import Counter

from mongo80 import declared_transactions as cases


def selected(step):
    return cases.PROBE in step.rules or cases.RETRY in step.rules


def sample(name, index, step, value):
    if step.command == "find" and cases.RETRY in step.rules:
        outcome = "published" if value["cursor"]["firstBatch"] else "empty"
    else:
        outcome = "active" if cases.PROBE in step.rules else "finished"
        if value["ok"] == 0:
            outcome = "aborted"
    return {"history": name, "step": index, "outcome": outcome}


def summarize(rows, observed):
    """Reconcile all reached positions, including a prefix before a later failure."""
    sites = [(name, i, step) for name, i, step in observed if selected(step)]
    if type(rows) is not list or len(rows) != len(sites):
        raise ValueError("missing or extra transaction observation")
    pending, effects, outcomes = {}, {}, Counter()
    for row, (name, i, step) in zip(rows, sites, strict=True):
        if not (type(row) is dict and set(row) == {"history", "step", "outcome"}
                and row["history"] == name and type(row["step"]) is int and row["step"] == i):
            raise ValueError("invalid transaction observation")
        outcome = row["outcome"]
        if cases.PROBE in step.rules:
            if outcome not in ("active", "aborted") or name in pending:
                raise ValueError("invalid transaction probe")
            pending[name] = "finished" if outcome == "active" else "aborted"
        elif step.command != "find":
            if outcome not in ("finished", "aborted") or pending.get(name, outcome) != outcome or name in effects:
                raise ValueError("inconsistent recovery decision")
            committed = outcome == "finished" and step.command == "commitTransaction"
            effects[name] = "published" if committed else "empty"
            outcomes[step.command + "." + outcome] += 1
        elif name not in effects or outcome != effects[name]:
            raise ValueError("inconsistent recovery visibility")
    return {"decisions": dict(sorted(outcomes.items())), "observations": rows}
