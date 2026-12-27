"""Exercise PyMongo's nearest read, latency window and two-choice selection."""

from types import SimpleNamespace

from mongo80 import server_choice
from mongo80.terms import Violation, check


def sample(spec):
    """Use a fixed topology and immutable pool loads. No fixture hostname is contacted."""
    from pymongo.hello import Hello
    from pymongo.read_preferences import ReadPreference
    from pymongo.server_description import ServerDescription
    from pymongo.synchronous.topology import Topology
    from pymongo.topology_description import TOPOLOGY_TYPE, TopologyDescription

    topology = spec["topology_description"]
    loads = {s["address"]: s["operation_count"] for s in spec["mocked_topology_state"]}
    servers = {}
    for server in topology["servers"]:
        host, port = server["address"].split(":")
        address = (host, int(port))
        kind = server["type"]
        role = ({"msg": "isdbgrid"} if kind == "Mongos" else
                {"setName": "rs", "isWritablePrimary": kind == "RSPrimary", "secondary": kind == "RSSecondary"})
        hello = Hello({"ok": 1, "maxWireVersion": 25, **role})
        servers[address] = ServerDescription(address, hello, round_trip_time=server["avg_rtt_ms"] / 1000)
    settings = SimpleNamespace(local_threshold_ms=15, heartbeat_frequency=10)
    rs = None if topology["type"] == "Sharded" else "rs"
    desc = TopologyDescription(getattr(TOPOLOGY_TYPE, topology["type"]), servers, rs, None, None, settings)
    preference = ReadPreference.NEAREST
    candidates = []
    for sd in desc.apply_selector(preference):
        name = "%s:%d" % sd.address
        candidates.append(SimpleNamespace(name=name, pool=SimpleNamespace(operation_count=loads[name])))
    if not candidates:
        raise ValueError("no suitable mocked nearest server")
    # _select_server asks select_servers for live Server objects. Supply the fixed selection
    # above and exercise the driver's own sampler and tie handling on every iteration.
    fixture = SimpleNamespace(select_servers=lambda *args: candidates)
    counts = dict.fromkeys(loads, 0)
    for _ in range(spec["iterations"]):
        chosen = Topology._select_server(fixture, preference, "find")
        counts[chosen.name] += 1
    return {"name": spec["name"], "window": sorted(c.name for c in candidates),
            "counts": counts, "total": sum(counts.values())}


def moving_average(spec):
    from pymongo.read_preferences import MovingAverage

    average = MovingAverage()
    if spec["avg_rtt_ms"] != "NULL":
        average.add_sample(spec["avg_rtt_ms"] / 1000)
    average.add_sample(spec["new_rtt_ms"] / 1000)
    return {"name": spec["name"], "ms": average.get() * 1000}


def observe(ports, req):
    from pymongo import MongoClient, ReadPreference
    from helper_target import observer

    listener = observer(tuple(("127.0.0.1", port) for port in ports))
    with MongoClient([f"127.0.0.1:{p}" for p in ports], event_listeners=[listener], retryReads=False,
                     serverSelectionTimeoutMS=10000, socketTimeoutMS=10000) as client:
        collection = client[req["database"]][req["collection"]].with_options(read_preference=ReadPreference.NEAREST)
        listener.active = True
        rows = list(collection.find({}))
        listener.active = False
    starts = [e for e in listener.events if e["databaseName"] == req["database"]
              and e["command"].get("find") == req["collection"] and e["command"].get("filter") == {}]
    first = starts[0] if starts else {"command": {}, "router": 0}
    live = {"rows": rows, "starts": len(starts), "router": first["router"],
            "mode": first["command"].get("$readPreference", {}).get("mode")}
    return {"live": live, "windows": [sample(spec) for spec in req["windows"]],
            "averages": [moving_average(spec) for spec in req["averages"]]}


def summarize(records, tasks, observed):
    """Replay even a rejected comparison. Validate the population before checking the intervals."""
    plans = [p for p in tasks if p.name == server_choice.NAME]
    passed = any(name == server_choice.NAME for name, _, _ in observed)
    if type(records) is not list or not int(passed) <= len(records) <= len(plans) <= 1:
        raise ValueError("missing or extra selection samples")
    if not records:
        return []
    step, = plans[0].steps
    record, = records
    if (type(record) is not dict or set(record) != {"history", "sample"} or record["history"] != plans[0].name
            or type(record["sample"]) is not dict or type(record["sample"].get("windows")) is not list):
        raise ValueError("invalid selection record")
    result = record["sample"]
    for spec, row in zip(step.request["windows"], result["windows"], strict=True):
        if (type(row) is not dict or type(row.get("counts")) is not dict or row.get("name") != spec["name"]
                or set(row["counts"]) != {s["address"] for s in spec["mocked_topology_state"]}
                or any(type(n) is not int or n < 0 for n in row["counts"].values())
                or type(row.get("total")) is not int or row["total"] != spec["iterations"]
                or sum(row["counts"].values()) != row["total"]):
            raise ValueError("invalid selection count")
    try:
        check(step.expect, result, {})
    except Violation as error:
        if passed:
            raise ValueError("unverified selection samples") from error
    else:
        if not passed:
            raise ValueError("selection mismatch without evidence")
    return records
