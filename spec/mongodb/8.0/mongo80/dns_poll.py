"""Periodic SRV lookup, retaining the identity of surviving seeds."""

from itertools import combinations

from .client import ClientHistory
from .dns_seeds import answers
from .dns_srv import decision
from .terms import Bag, OneOf, require
from .uri_parser import PROFILE, call


SUITE = "dns-poll"
POLL = "dns_poll"
RETRY = "dns_retry"
LIMIT = "dns_host_limit"
INTERVAL = "dns_interval"
HANDLED = range(1, 14)
TTL = 86400
HEARTBEAT = 1350


def address(record):
    return record["target"].lower().removesuffix(".") + ":" + str(record["port"])


def roster(old, valid, limit):
    """Every surviving host keeps its position in the selected set."""
    require(len(set(old)) == len(old) and (not limit or len(old) <= limit), "initial roster")
    if not valid:
        return Bag(old)
    retained = [k for k in old if k in valid]
    new = sorted(set(valid) - set(old))
    if not limit or len(retained) + len(new) <= limit:
        return Bag(retained + new)
    if len(retained) == limit:
        return Bag(retained)
    return OneOf(tuple(Bag(retained + list(group)) for group in combinations(new, limit - len(retained))))


def initial(n, zone):
    server = "test3" if n == 9 else "test22" if n == 13 else "test1"
    option = {9: "&loadBalanced=true", 10: "&srvMaxHosts=0", 11: "&srvMaxHosts=2", 12: "&srvMaxHosts=2",
              13: "&srvServiceName=customname", "legacy": "&replicaSet=repl0",
              "replica": "&replicaSet=repl0&directConnection=false"}.get(n, "")
    uri = f"mongodb+srv://{server}.test.build.10gen.cc/?heartbeatFrequencyMS={HEARTBEAT}" + option
    spec = answers(zone, uri)
    if n == 13:
        # Polling case 13 says "both records", as does the two-seed JSON
        # fixture. The setup table itself supplies just the first one.
        spec["records"].append({"target": "localhost.test.build.10gen.cc", "port": 27018})
    return {"uri": uri, **spec}


def published(row, initial_records):
    """Apply add, remove and replace operations from the numbered cases."""
    n = row["case"]
    changes = [{k: record[k] for k in ("target", "port")} for record in row["changes"]]
    if n in (1, 9, 14, 15):
        return [*initial_records, *changes]
    if n in (2, 3, 10, 12):
        require(changes[0] in initial_records, "record to replace")
        return [r for r in initial_records if r != changes[0]] + changes[1:]
    require(n in (4, 5, 6, 7, 8, 11, 13), "published polling case")
    return changes


def scan(rule, spec, old, records, *, mode="answer", ttl=TTL, limit=0, due=True,
         topology="Sharded", prior=TTL * 1000):
    enabled = topology in ("Sharded", "Unknown")
    inputs = {"mode": mode, "service": spec["service"], "records": records, "ttl": ttl, "due": due,
              "sharded": topology == "Sharded"}
    valid = [address(r) for r in records if decision(spec["host"], r["target"]) == "VALID"]
    retry = not valid or mode != "answer"
    updated = enabled and due
    interval = (HEARTBEAT if retry else max(ttl * 1000, 60000)) if updated else prior
    return call("client_get_server_descriptions", rule, inputs=inputs, topology=topology, enabled=enabled,
                lookups=[spec["service"]] if updated else [], interval=interval, known=0,
                seeds=roster(old, valid if updated and not retry else [], limit),
                retained=True, addedUnknown=True)


def program(name, spec, old, *updates):
    start = call("client_new", POLL, inputs=spec, lookups=[spec["service"], spec["host"]], seeds=Bag(old))
    steps = (start, *updates, call("client_destroy", POLL))
    return ClientHistory("dns_poll_" + str(name), steps, profile=PROFILE)


def histories(rows, zone):
    result = []
    for row in rows:
        n = row["case"]
        if n not in HANDLED:
            continue
        spec = initial(n, zone)
        require(all(r["service"] == spec["service"] for r in row["changes"]), "published service")
        old = [address(r) for r in spec["records"]]
        changed = published(row, spec["records"])
        rule = RETRY if n in (6, 7, 8) else LIMIT if n in (10, 11, 12) else POLL
        mode = {6: "timeout", 7: "notFound"}.get(n, "answer")
        steps = [scan(rule, spec, old, changed, mode=mode, limit=2 if n in (11, 12) else 0,
                      topology="LoadBalanced" if n == 9 else "Sharded")]
        if rule == RETRY:
            steps.append(scan(rule, spec, old, spec["records"][:1], ttl=90))
        result.append(program(n, spec, old, *steps))
    for mode, topology in (("replica", "ReplicaSetNoPrimary"), ("legacy", "Unknown")):
        spec = initial(mode, zone)
        old = [address(r) for r in spec["records"]]
        result.append(program(mode, spec, old, scan("dns_topology", spec, old, spec["records"][:1], topology=topology)))
    spec = initial(1, zone)
    old = [address(r) for r in spec["records"]]
    result.append(program("interval", spec, old,
                          scan(INTERVAL, spec, old, [], due=False),
                          scan(INTERVAL, spec, old, spec["records"], ttl=1),
                          scan(INTERVAL, spec, old, [], due=False, prior=60000),
                          scan(INTERVAL, spec, old, spec["records"], ttl=75)))
    invalid = {"target": "localhost.build.10gen.cc", "port": 27019}
    valid = {"target": "LOCALHOST.TEST.BUILD.10GEN.CC.", "port": 27019}
    result.append(program("filter", spec, old, scan(RETRY, spec, old, [invalid]),
                          scan(RETRY, spec, old, [invalid, valid, spec["records"][1]])))
    return result
