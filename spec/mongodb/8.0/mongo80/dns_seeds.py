"""Initial SRV discovery, up to the first topology scan."""

from itertools import combinations

from .client import ClientHistory
from .terms import Bag, OneOf, require
from .uri_parser import PROFILE, call


SUITE = "dns-seeds"
ORDER = "dns-order"
SEEDS = "dns_seeds"
ERROR = "dns_reject"
OPTIONS = "dns_options"


def names(uri):
    prefix = "mongodb+srv://"
    require(uri.startswith(prefix), "SRV scheme")
    authority, _, rest = uri[len(prefix):].partition("/")
    host = authority.rsplit("@", 1)[-1]
    opts = dict(pair.split("=", 1) for pair in rest.partition("?")[2].split("&") if pair)
    return host, "_" + opts.get("srvServiceName", "mongodb") + "._tcp." + host


def answers(records, uri):
    host, service = names(uri)
    srv = [dict(target=r["target"], port=r["port"]) for r in records.get(service.lower(), ()) if r["kind"] == "SRV"]
    txt = ["".join(r["strings"]) for r in records.get(host.lower(), ()) if r["kind"] == "TXT"]
    return {"service": service, "host": host, "records": srv, "text": txt}


def choose(case, srv):
    possible = [f'{s["target"]}:{s["port"]}' for s in srv]
    if "seeds" in case:
        expected = case["seeds"]
        require(sorted(expected) == sorted(possible) and len(expected) == case.get("numSeeds", len(expected)),
                "published SRV seeds")
        return Bag(expected)
    count = case["numSeeds"]
    require(0 < count < len(possible), "limited seed set")
    return OneOf(tuple(Bag(list(group)) for group in combinations(possible, count)))


def plan_name(row):
    return ("dns_seed_" + row["group"] + "_" + row["name"]).replace("-", "_").lower()


def variants(row, records):
    case = row["test"]
    dns = answers(records, case["uri"])
    if row["name"] != "srv-service-name":
        yield plan_name(row), case, dns
        return
    # The setup table supplies one record for test22. The JSON test
    # expects two seeds. Keep both sources, with explicit DNS inputs.
    host = "localhost.test.build.10gen.cc"
    require(dns["service"] == "_customname._tcp.test22.test.build.10gen.cc"
            and dns["records"] == [{"target": host, "port": 27017}]
            and case["seeds"] == [host + ":27017", host + ":27018"], "review custom service sources")
    yield plan_name(row) + "_zone", {**case, "seeds": case["seeds"][:1]}, dns
    yield plan_name(row) + "_json", case, {**dns, "records": [*dns["records"], {"target": host, "port": 27018}]}


def histories(rows, records):
    result = []
    for name, case, dns in (v for row in rows for v in variants(row, records)):
        inputs = {"uri": case["uri"], **dns}
        if case.get("error"):
            # Parsing a port or multiple hosts must fail without resolution.
            check = {"lookups": []} if any(ch in dns["host"] for ch in ":,") else {}
            steps = (call("client_new", ERROR, inputs=inputs, success=False, **check),)
        else:
            extra = case.get("parsed_options", {})
            step = call("client_new", SEEDS, inputs=inputs, lookups=[dns["service"], dns["host"]],
                        seeds=choose(case, dns["records"]))
            inspect = call("client_get_uri", OPTIONS,
                           inputs={"options": list(case.get("options", {})), "parsed": extra},
                           options=case.get("options", {}), parsed={k: True for k in extra})
            steps = (step, inspect, call("client_destroy", SEEDS))
        result.append(ClientHistory(name, steps, profile=PROFILE))
    return result


def order(rows, records):
    """Check resolution order independently of the rejection verdict."""
    result = []
    for row in rows:
        if not row["name"].startswith("srvMaxHosts-conflicts_with_"):
            continue
        uri = row["test"]["uri"]
        dns = answers(records, uri)
        require(row["test"]["error"] and dns["records"], "conflicting positive srvMaxHosts")
        key, value = {"replica-set": ("replicaSet", "repl0"), "load-balanced": ("loadBalanced", "true")}[row["group"]]
        conflict = key + "=" + value
        setting = uri.partition("?")[2].split("&")
        explicit = conflict in setting
        require("srvMaxHosts=1" in setting and explicit != row["name"].endswith("-txt")
                and explicit != any(conflict in s.split("&") for s in dns["text"]), "source of conflicting option")

        def compare(name, connection):
            inputs = {"uri": connection, **dns}
            public = call("client_new", "dns_order", inputs=inputs,
                          success=False, lookups=[dns["service"], dns["host"]])
            result.append(ClientHistory(name, (public,), profile=PROFILE))
            if conflict in connection.partition("?")[2].split("&"):
                release = call("client_new", "dns_parse_261", inputs=inputs, success=False, lookups=[])
                result.append(ClientHistory(name + "_261", (release,), profile=PROFILE))

        compare(plan_name(row) + "_order", uri)
        if not explicit:
            # Hold the published TXT and SRV replies fixed. Add only the conflicting URI setting.
            compare(plan_name(row) + "_both", uri + "&" + conflict)
    return result
