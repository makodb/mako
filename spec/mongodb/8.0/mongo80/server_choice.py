"""Compute read preference, staleness, tag and latency filters on finite topology descriptions."""

from dataclasses import replace

from . import library
from .driver_runtime import call
from .terms import Contains, Distance, Kind, Long, require

PREFIX = "driver-library-select-"
STALE = "drivers/max-staleness/tests/"
SELECTION = "drivers/server-selection/tests/"


def addresses(servers):
    return sorted(s["address"] for s in servers)


def lag(secondary, primary, secondaries, heartbeat):
    """Times are milliseconds. The estimate with a primary may be negative."""
    def written(server):
        return int(server["lastWrite"]["lastWriteDate"]["$numberLong"])

    if primary:
        return ((secondary["lastUpdateTime"] - written(secondary)) -
                (primary["lastUpdateTime"] - written(primary)) + heartbeat)
    return max(written(s) for s in secondaries) - written(secondary) + heartbeat


def suitable(topology, mode, tags, limit, heartbeat, excluded, write):
    servers = topology["servers"]
    available = [s for s in servers if s["address"] not in excluded]
    kind = topology["type"]
    if kind == "Unknown":
        return []
    if kind == "Single":
        return [s for s in available if s["type"] != "Unknown"]
    if kind in ("Sharded", "LoadBalanced"):
        wanted = "Mongos" if kind == "Sharded" else "LoadBalancer"
        return [s for s in available if s["type"] == wanted]
    require(kind in ("ReplicaSetWithPrimary", "ReplicaSetNoPrimary"), "replica set topology")
    primaries = [s for s in servers if s["type"] == "RSPrimary"]
    require(len(primaries) == int(kind == "ReplicaSetWithPrimary"), "one known primary at most")
    primary = primaries[0] if primaries else None
    ready = [s for s in primaries if s["address"] not in excluded]
    if write or mode == "Primary" or (mode == "PrimaryPreferred" and ready):
        return ready
    require(mode in ("Secondary", "SecondaryPreferred", "PrimaryPreferred", "Nearest"), "selection mode")
    secondaries = [s for s in servers if s["type"] == "RSSecondary"]
    matches = [s for s in secondaries if s["address"] not in excluded and (
        limit is None or lag(s, primary, secondaries, heartbeat) <= limit * 1000)]
    if mode == "Nearest":
        matches += ready
    for tag in tags or [{}]:
        subset = [s for s in matches if all(s.get("tags", {}).get(k) == v for k, v in tag.items())]
        if subset:
            return subset
    return ready if mode == "SecondaryPreferred" else []


def decide(spec):
    topology = spec["topology_description"]
    prefs = spec["read_preference"]
    mode = prefs.get("mode", "Primary")
    heartbeat = spec.get("heartbeatFrequencyMS", 60000)
    limit = prefs.get("maxStalenessSeconds")
    if limit == -1:
        limit = None
    if limit is not None and (mode == "Primary" or type(limit) is not int or limit <= 0 or
                              topology["type"].startswith("ReplicaSet") and
                              (limit < 90 or limit * 1000 < heartbeat + 10000)):
        return {"compatible": False}
    excluded = set(addresses(spec.get("deprioritized_servers", [])))
    for omitted in (excluded, set()) if excluded else (set(),):
        candidates = suitable(topology, mode, prefs.get("tag_sets"), limit, heartbeat, omitted,
                              spec.get("operation", "read") == "write")
        if candidates:
            break
    shortest = min((s["avg_rtt_ms"] for s in candidates), default=0)
    nearby = [s for s in candidates if s["avg_rtt_ms"] <= shortest + 15]
    return {"compatible": True, "suitable": addresses(candidates), "window": addresses(nearby)}


def average(previous, sample):
    return sample if previous == "NULL" else (4 * previous + sample) / 5


def published(doc):
    if doc.get("error"):
        return {"compatible": False}
    return {"compatible": True, "suitable": addresses(doc["suitable_servers"]),
            "window": addresses(doc["in_latency_window"])}


def fixture(doc):
    """Translate only the input topology. Keep expected server addresses out of the adapter."""
    topology = doc["topology_description"]
    prefs = doc["read_preference"]
    excluded = set(addresses(doc.get("deprioritized_servers", [])))
    servers = []
    for source in topology["servers"]:
        server = dict(source)
        if "lastWrite" in server:
            server["writtenMS"] = Long(int(server.pop("lastWrite")["lastWriteDate"]["$numberLong"]))
        if server["address"] in excluded:
            server["deprioritized"] = True
        servers.append(server)
    return {"topology": topology["type"], "servers": servers, "heartbeat": doc.get("heartbeatFrequencyMS", 60000),
            "operation": doc.get("operation", "read"), "mode": prefs.get("mode", "Primary"),
            "tags": prefs.get("tag_sets", []), "maxSeconds": prefs.get("maxStalenessSeconds", -1)}


def rule(doc, prediction):
    if "maxStalenessSeconds" in doc["read_preference"]:
        if not prediction["compatible"]:
            return "max_invalid"
        if doc["topology_description"]["type"] == "ReplicaSetNoPrimary":
            return "max_secondary"
        if doc["topology_description"]["type"] == "ReplicaSetWithPrimary":
            return "max_primary"
        return "max_routed"
    if doc.get("deprioritized_servers"):
        return "deprioritized"
    if doc.get("operation") == "write":
        return "writes"
    return "suitable"


def selection(row):
    inputs = row["input"]
    prediction = decide(inputs)
    require(prediction == row["expected"], "published selection and formal model disagree")
    result = True if prediction["compatible"] else Kind.BOOLEAN
    step = call("read_prefs_is_valid", "client.select_" + rule(inputs, prediction), result, selectionFixture=fixture(inputs))
    expected = Contains({**step.expect.fields, "selection": prediction}, step.expect.absent)
    return library.program("select-" + row["name"], replace(step, expect=expected))


def rtt(row):
    inputs = row["input"]
    previous, sample = inputs["avg_rtt_ms"], inputs["new_rtt_ms"]
    predicted = average(previous, sample)
    require(abs(predicted - row["expected"]) < 1e-10, "RTT example and formula disagree")
    # The C getter is integral in milliseconds. For fractional inputs or outputs, a separate
    # scaled schedule tests the linear average using whole units. It cannot establish sub-ms storage.
    scale = 1000 if any(n != "NULL" and n != int(n) for n in (previous, sample, predicted)) else 1
    request = {"sample": round(sample * scale), "scale": scale}
    if previous != "NULL":
        request["previous"] = round(previous * scale)
    require(abs(round(predicted * scale) - predicted * scale) < 1e-7, "integral RTT prediction")
    tag = "average_scaled" if scale != 1 else "average"
    step = call("server_description_round_trip_time", "client.select_" + tag,
                Long(round(predicted * scale)), rttFixture=request)
    return library.program("select-" + row["name"], step)


def histories(rows):
    return [rtt(row) if row["family"] == "rtt" else selection(row) for row in rows if row["family"] != "window"]


SUITE = "selection-samples"
NAME = "helper_nearest_selection"


def probabilities(counts):
    """For a fixed window, sum over ordered pairs sampled without replacement."""
    require(counts and all(type(n) is int and n >= 0 for n in counts.values()), "nonnegative operation counts")
    if len(counts) == 1:
        return dict.fromkeys(counts, 1)
    pairs = len(counts) * (len(counts) - 1)
    # A strictly lighter server wins in both orders. Ties split the pair's mass equally.
    return {a: sum(2 * (n < k) + (n == k) for b, k in counts.items() if a != b) / pairs
            for a, n in counts.items()}


def expected_window(row):
    spec = row["input"]
    window = decide({"topology_description": spec["topology_description"],
                     "read_preference": {"mode": "Nearest"}})["window"]
    counts = {s["address"]: s["operation_count"] for s in spec["mocked_topology_state"]}
    require(len(counts) == len(spec["mocked_topology_state"]) and sorted(counts) == window, "mocked topology")
    forecast = probabilities(counts)
    published = row["expected"]["expected_frequencies"]
    tolerance, size = row["expected"]["tolerance"], spec["iterations"]
    require(forecast.keys() == published.keys() and 0 <= tolerance < 1 and type(size) is int and size > 0,
            "expected in-window frequency keys and iterations")
    bounds = {}
    for key, probability in forecast.items():
        value = published[key]
        require(0 <= value <= 1 and abs(value - probability) <= tolerance, "published in-window distribution")
        # Zero/one mass reflects a deterministic exclusion or choice, even with a wide published tolerance.
        if probability in (0, 1):
            bounds[key] = int(probability * size)
        else:
            bounds[key] = Distance(max(0, round((value - tolerance) * size, 9)),
                                   min(size, round((value + tolerance) * size, 9)))
    return {"name": row["name"], "window": window, "counts": bounds, "total": size}


def window_program(rows):
    from . import server_routers
    from .driver_helpers import Program
    from .pool_events import Check

    windows, averages, choices, samples = [], [], [], []
    for row in rows:
        data = {"name": row["name"], **row["input"]}
        if row["family"] == "window":
            windows.append(data)
            choices.append(expected_window(row))
        elif row["family"] == "rtt":
            averages.append(data)
            ms = average(data["avg_rtt_ms"], data["new_rtt_ms"])
            require(abs(ms - row["expected"]) < 1e-10, "published moving average")
            samples.append({"name": row["name"], "ms": Distance(max(0, ms - 1e-9), ms + 1e-9)})
    require((len(windows), len(averages)) == (8, 7), "complete nearest and RTT samples")
    request = {"database": "selection", "collection": "read", "windows": windows, "averages": averages}
    expected = {"live": {"rows": [], "mode": "nearest", "starts": 1, "router": Distance(1, 2)},
                "windows": choices, "averages": samples}
    rules = ("client.select_nearest", "client.select_frequencies", "client.select_avg_float")
    return Program(NAME, (Check("find", request, rules, expected),), server_routers.PROFILE, SUITE, 0)
