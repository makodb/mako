"""Bind extra public CMAP observations to exact sites of an audited source case."""

from dataclasses import dataclass
import json

from mongo80 import pool_supplement as model, runner_cases


@dataclass(frozen=True)
class Witness:
    primary: str
    # Each source pointer owns a separate shape. No whole-case promotion.
    sites: dict


def operation(offset, subject):
    return {f"/operations/{offset}": {"kind": "success", "subject": subject}}


def group(offset, client, names):
    path = f"/expectEvents/{offset}"
    shape = {path: {"kind": "eventGroups", "subject": client, "channel": "cmap",
                    "count": len(names), "ignoreExtra": False}}
    for i, name in enumerate(names):
        shape[f"{path}/events/{i}"] = {"kind": "events", "subject": name, "channel": "cmap"}
    return shape


def exact(given, required):
    if json.dumps(given, sort_keys=True) != json.dumps(required, sort_keys=True):
        raise ValueError("changed supplemental CMAP evidence")


def runner(plan, data=None):
    from published_runner import idle_pool, inserts
    suite = plan.suite.removeprefix("unified/")
    req = plan.steps[0].request
    if suite == runner_cases.IDLE:
        primary = runner_cases.idle_pool()
        if data is not None:
            idle_pool(data, primary)
        return Witness(primary.name, operation(0, suite))
    primary = runner_cases.inserts(suite, plan.index)
    names = [name for name in req["observe"] if name.startswith("connection")]
    group_index = int(suite == runner_cases.TYPE)
    if data is not None:
        inserts(data, suite, plan.index, primary)
        test = data["tests"][plan.index]
        client, db, col = data["createEntities"]
        exact([client["client"]["observeEvents"], db["database"]["databaseName"],
               col["collection"]["collectionName"], test["operations"][0]["arguments"]],
              [req["observe"], req["database"], req["collection"], {"document": req["document"]}])
        exact(test["expectEvents"][group_index], {"client": "client0", "eventType": "cmap",
                                                 "events": [{name: {}} for name in names]})
    return Witness(primary.name, group(group_index, "client0", names))


def registered():
    plans = model.histories()
    result = {(p.suite + ".json", p.index): p for p in plans}
    if len(result) != len(plans) or len({p.name for p in plans}) != len(plans):
        raise ValueError("duplicate supplemental CMAP program")
    return result


def describe(plan, row, data=None):
    witness = runner(plan, data)
    if (row.get("history") != witness.primary or row["gate"] != "candidate" or not row.get("checked")
            or (row["suite"], row["testIndex"]) != (plan.suite + ".json", plan.index)):
        raise ValueError("missing primary CMAP source witness")
    paths = {f"/tests/{plan.index}{key}": shape for key, shape in witness.sites.items()}
    return {"history": plan.name, "paths": list(paths)}, paths


def validate(row, program, deployed, peers):
    if program is None:
        if "poolObserver" in row:
            raise ValueError("unregistered supplemental CMAP history")
        return
    binding, _ = describe(program, row)
    exact(row.get("poolObserver"), binding)
    topology = {"standalone": "single", "replica": "replicaset", "voters": "replicaset"}
    if (deployed.get(program.name) != program.profile or program.name in peers
            or topology[program.profile] not in row["ordinary"]):
        raise ValueError("invalid supplemental CMAP deployment")


def selected(row):
    program = registered().get((row["suite"], row["testIndex"]))
    if program is None:
        raise ValueError("unregistered supplemental CMAP source")
    binding, shapes = describe(program, row)
    exact(row["poolObserver"], binding)
    return shapes
