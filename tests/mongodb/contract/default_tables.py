"""Index the public test of read and write defaults separately from admission."""

import re
from textwrap import dedent


SOURCE = "release/jstests/sharding/read_write_concern_defaults_application.js"
SKIP = {
    "does not accept read or write concern": "noDefaults",
    "internal command": "internal",
    "only on shard server": "shardOnly",
    "not profiled or logged": "noObserver",
    "TODO SERVER-45478": "deferred",
    "The create command is not passed through and instead it goes out to the shards as "
    "_shardsvrCreateCollection with the user-specified write concern": "forwarded",
    "does not accept read or write concern (accepts writeConcern, but only explicitly and when "
    "_secondaryThrottle is true)": "explicitThrottle",
}
LATE = "special case (must run after all other commands)"


def definition(key, start, body):
    def value(name, default=None):
        matches = re.findall(r"^" + name + r": (.*?),?$", body, re.MULTILINE)
        if not matches and default is not None:
            return default
        if len(matches) != 1:
            raise ValueError(f"invalid default concern property {key}.{name}")
        return matches[0]

    def flag(name, default=None):
        v = value(name, default)
        if v not in ("true", "false"):
            raise ValueError(f"unreviewed default concern flag {key}.{name}")
        return v == "true"

    target = value("target", '"both"')
    if target not in ('"both"', '"replset"', '"sharded"'):
        raise ValueError(f"unknown deployment {target} for {key}")
    return {"line": start + 1, "decision": "test", "read": flag("checkReadConcern"),
            "write": flag("checkWriteConcern"), "deployment": target.strip('"'),
            "config": flag("shardedTargetsConfigServer", "false"),
            "observer": "log" if flag("useLogs", "false") else "profile"}


def table(text, active):
    """Read flat properties, leaving command functions and setup code unevaluated."""
    lines = text.splitlines()
    start, = [i for i, line in enumerate(lines) if line == "let testCases = {"]
    end = lines.index("};", start + 1)
    late, = [i for i, line in enumerate(lines) if line == "let setDefaultRWConcernActualTestCase = {"]
    records = {}
    for i in range(start + 1, end):
        item = re.fullmatch(r"    (\w+): (.*)", lines[i])
        if not item or item[1] not in active:
            continue
        key, value = item.groups()
        if key in records:
            raise ValueError(f"duplicate default concern case {key}")
        if value == "{":
            block = dedent("\n".join(lines[i + 1:lines.index("    },", i + 1, end)]))
            skip = re.fullmatch(r'skip:\s*"([^"]+)",?', block)
            if not skip:
                records[key] = definition(key, i, block)
                continue
        else:
            skip = re.fullmatch(r'\{skip: "([^"]+)"\},', value)
        if skip and skip[1] == LATE and key == "setDefaultRWConcern":
            block = dedent("\n".join(lines[late + 1:lines.index("};", late + 1)]))
            records[key] = {**definition(key, late, block), "scheduledAfter": i + 1}
        elif skip and skip[1] in SKIP:
            records[key] = {"line": i + 1, "decision": SKIP[skip[1]], "reason": skip[1]}
        else:
            raise ValueError(f"unknown default concern exemption for {key}")
    if missing := active - records.keys():
        raise ValueError(f"missing default concern entries for {sorted(missing)}")
    return records


def attach(commands, docs):
    records = table(docs[SOURCE], {r["command"] for r in commands if not r["removed"]})
    for row in commands:
        if not row["removed"]:
            row["concernDefaults"] = {"source": SOURCE, **records[row["command"]]}


def bind(entries, plans):
    """Count distinct command/profile/scenario triples with their own observation."""
    from collections import Counter, defaultdict
    from mongo80 import applied_defaults as model
    from mongo80.terms import same_pattern
    import matrix

    found = defaultdict(dict)
    for plan in plans:
        for i, step in enumerate(plan.steps, 1):
            if type(step) is not model.Application or step.command not in entries:
                continue
            name = step.command
            spec = entries[name]["concernDefaults"]
            key = (plan.profile, step.scenario)
            if (spec["decision"] != "test" or spec["observer"] != step.observer
                    or matrix.outcome(step.expect) != "ok" or i == len(plan.steps)
                    or key in found[name]):
                raise ValueError(f"unmatched default concern check {name}")
            sent, effective = model.requirements(name, step.scenario)
            observed = {k: v for k, v in step.request.items() if k in ("writeConcern", "readConcern")}
            expected = {k + "Concern" for k in ("read", "write") if spec[k]}
            if (set(effective) != expected or not same_pattern(sent, observed)
                    or not same_pattern(plan.steps[i], model.observation(plan.profile, step, effective))):
                raise ValueError(f"incorrect default concern observation {name}")
            found[name][key] = {"profile": plan.profile, "scenario": step.scenario, "history": plan.name,
                                "step": i, "observerStep": i + 1}
    counts = Counter()
    for name, entry in entries.items():
        if entry["removed"]:
            continue
        spec = entry["concernDefaults"]
        counts[spec["decision"]] += 1
        if spec["decision"] != "test":
            continue
        counts[spec["observer"]] += 1
        counts["read"] += int(spec["read"])
        counts["write"] += int(spec["write"])
        profiles = {"both": ["replica", "router"], "replset": ["replica"], "sharded": ["router"]}[spec["deployment"]]
        if name == "cloneCollectionAsCapped":
            profiles = ["replica"]
            spec["availability"] = "release/jstests/auth/lib/commands_lib.js#L2835-L2837"
        cases = {(p, s) for p in profiles for s in model.SCENARIOS}
        if found[name].keys() - cases:
            raise ValueError(f"inapplicable default concern profile {name}")
        counts["cases"] += len(cases)
        counts["measured"] += len(found[name])
        counts["completeSets"] += int(len(found[name]) == len(cases))
        spec["cases"] = len(cases)
        spec["checks"] = [found[name][k] for k in sorted(found[name])]
    return dict(sorted(counts.items()))
