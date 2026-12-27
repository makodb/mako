"""Join public command pages to the release write-concern test tables."""

from collections import Counter
import re


SOURCE = "release/jstests/libs/write_concern_all_commands.js"
SKIPS = {
    "does not accept write concern": "unsupported",
    "not supported on timeseries views": "unsupportedView",
    "not applicable on timeseries views": "inapplicableView",
    "deprecated": "deprecated",
    "internal command": "internal",
    "unrelated": "unrelated",
    "only exist on direct shard connection": "directShardOnly",
}


def table(text, variable, active, base=None):
    """Read top-level entries only. Do not execute a test, function or setup."""
    lines = text.splitlines()
    start, = [i for i, line in enumerate(lines) if line == "const " + variable + " = {"]
    end = lines.index("};", start + 1)
    rows = {}
    for i in range(start + 1, end):
        item = re.fullmatch(r"    (\w+): (.*)", lines[i])
        if not item or item[1] not in active:
            continue
        key, body = item.groups()
        if key in rows:
            raise ValueError(f"duplicate write concern entry for {key}")
        row = {"line": i + 1}
        if body == "{":
            row["decision"] = "test"
        elif skip := re.fullmatch(r'\{skip: "([^"]+)"\},', body):
            if skip[1] not in SKIPS:
                raise ValueError(f"unknown write concern exemption for {key}")
            row.update(decision=SKIPS[skip[1]], reason=skip[1])
        elif base is not None and (link := re.fullmatch(r'wcCommandsTests\["(\w+)"\],', body)):
            target = link[1]
            if base.get(target, {}).get("decision") != "test":
                raise ValueError(f"unknown write concern target for {key}")
            row.update(decision="reuse" if target == key else "otherCommand", target=target)
        else:
            raise ValueError(f"unknown write concern entry for {key}")
        rows[key] = row
    if missing := active - rows.keys():
        raise ValueError(f"missing write concern entries for {sorted(missing)}")
    return rows


def attach(commands, docs):
    active = {r["command"] for r in commands if not r["removed"]}
    ordinary = table(docs[SOURCE], "wcCommandsTests", active)
    views = table(docs[SOURCE], "wcTimeseriesViewsCommandsTests", active, ordinary)
    for row in commands:
        name = row["command"]
        if name in active:
            row["writeConcern"] = {"source": SOURCE, "ordinary": ordinary[name], "timeSeries": views[name]}


def inspect(item, requests, totals):
    """Only credit an explicit requirement on the raw command, never the table itself."""
    from mongo80.terms import Contains, Number
    import matrix

    verdicts = Counter()
    examples = {}
    for step, site in requests:
        if "writeConcern" not in step.request:
            continue
        result = step.expect
        disposition = matrix.outcome(result)
        if type(result) is Contains:
            if disposition == "error" and result.fields.get("code") == Number(72, True):
                disposition = "unsupported" if "writeConcernError" in result.absent else "invalidOptions"
            elif disposition == "ok" and "writeConcernError" in result.absent:
                disposition = "acknowledged"
        verdicts[disposition] += 1
        examples.setdefault(disposition, site)
    classification = item["ordinary"]["decision"]
    totals[classification] += 1
    totals["viewOther"] += item["timeSeries"]["decision"] == "otherCommand"
    if classification == "unsupported":
        totals["unsupportedChecked"] += bool(verdicts["unsupported"])
    if classification == "test":
        totals["acknowledged"] += bool(verdicts["acknowledged"])
    return {**item, "observations": dict(sorted(verdicts.items())), "examples": examples}
