"""Live initial discovery with a private DNS zone and pinned MongoDB."""

from collections import Counter
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile

import bsoncodec
import contract
import contract_export
import dns_deployment
import dns_network
import driver
import driver_model
from mongo80 import dns_public
from mongo80.terms import Bag, OneOf, Violation, check
import pool_target
import sources
import targets


PREFER = "MONGOC_EXPERIMENTAL_SRV_PREFER_TCP"


def instances(plans):
    for plan in plans:
        yield plan, True
        # With username/password the published cases forbid ping but
        # require a monitoring scan. Use the background pool only.
        if "@" not in plan.steps[0].request["uri"]:
            yield plan, False


def wait_for(plan):
    if not plan.eventual or "hosts" not in plan.eventual.fields:
        return 0
    wanted = plan.eventual.fields["hosts"]
    options = wanted.choices if type(wanted) is OneOf else (wanted,)
    if not options or any(type(entry) is not Bag for entry in options):
        raise ValueError("expected complete host rosters")
    count, = {len(entry.members) for entry in options}
    return count


def request(plan, ca, pooled):
    first = plan.steps[0].request
    inspect = plan.steps[1].request if plan.eventual else {}
    return {"uri": first["uri"], "ca": str(ca), "pooled": pooled, "ping": plan.ping,
            "waitFor": wait_for(plan), "parsed": inspect.get("parsed", {}), "options": inspect.get("options", [])}


def verify(plan, result, observed, protocol):
    # Only consider the DNS discovery operations. The monitors also
    # resolve ordinary A and AAAA addresses after construction.
    queries = [(name, kind, wire) for name, kind, wire in observed if kind in ("SRV", "TXT")]
    first = plan.steps[0].expect.fields
    check(first["success"], result["success"], {})
    if "lookups" in first:
        expected = [(host.lower(), kind, protocol)
                    for host, kind in zip(first["lookups"], ("SRV", "TXT"))]
        if queries != expected:
            raise Violation(f"{plan.name} expected {expected} but saw {queries}")
    if not first["success"]:
        check(True, result.get("hasError"), {})
        if "pinged" in result or "seeds" in result:
            raise Violation("discovery continued after constructor failure")
        return
    check(first["seeds"], result.get("seeds"), {})
    for key in ("options", "parsed"):
        check(plan.steps[1].expect.fields[key], result.get(key), {})
    check(plan.eventual, result, {})
    if plan.ping:
        check(True, result.get("ok"), {})
    elif "ok" in result:
        raise Violation("unexpected ping result")


def observe(binary, zone, plan, ca, pooled, protocol):
    if plan not in contract.local_cases()[dns_public.SUITE] or protocol not in ("udp", "tcp"):
        raise ValueError("unregistered DNS deployment")
    if not pooled and "@" in plan.steps[0].request["uri"]:
        raise ValueError("credential examples require background monitoring")
    zone.reset(plan.name.endswith("_json"))
    env = driver.adapter_env(binary).copy()
    env.pop(PREFER, None)
    if protocol == "tcp":
        env[PREFER] = "1"
    args = bsoncodec.encode(request(plan, ca, pooled))
    proc = subprocess.run([binary, "--fixture"], env=env, input=args, capture_output=True, timeout=20)
    if proc.returncode:
        raise ValueError(f"DNS client {plan.name} exited {proc.returncode}")
    result, = driver.decode_results(proc.stdout, 1)
    queries = zone.snapshot()
    verify(plan, result, queries, protocol)
    return Counter(kind for _, kind, _ in queries if kind in ("SRV", "TXT"))


def campaign(directory, mongod, mongos, binary, plans, records):
    counts = {}
    with dns_network.serve(records) as zone:
        for authorized in (False, True):
            for sharded in (False, True):
                root = directory / f"deployment-{int(authorized)}-{int(sharded)}"
                with dns_deployment.deployment(root, mongod, mongos, sharded=sharded, authorized=authorized) as ca:
                    for protocol in ("udp", "tcp"):
                        for plan, pooled in instances(plans):
                            if (plan.group != "replica-set") != sharded:
                                continue
                            label = "/".join(("auth" if authorized else "noauth", protocol, plan.group,
                                              "pool" if pooled else "single"))
                            tally = counts.setdefault(label, Counter())
                            tally.update(observe(binary, zone, plan, ca, pooled, protocol))
                            tally["programs"] += 1
                            tally["rejected"] += plan.eventual is None
                            tally["pinged"] += plan.ping
                            tally["rosters"] += wait_for(plan) > 0
                            tally["initial"] += plan.eventual is not None
    return counts


def replay():
    dns_network.isolated()
    spec, harness = contract.contract_id(), contract.harness_id()
    sources.verify_inventory()
    contract.compile_plans("all")
    cases = driver_model.select_suites(dns_public.SUITE)[dns_public.SUITE]
    manifest = contract_export.manifest(contract_export.verify(cases))
    plans = [plan for _, plan, _ in cases]
    records = {r["owner"]: r["answers"] for r in sources.rows("dns_zone")}
    wheels = pool_target.prepare(True)
    mongod = targets.mongodb_binary(True)
    mongos = targets.mongodb_binary(True, "mongos")
    server = json.loads((sources.HOME.parent / "reference.json").read_text())["mongodb"]["version"]
    with tempfile.TemporaryDirectory() as directory:
        binary = driver.compile_adapter(directory, True, live_dns=True).with_name("driver-live-dns")
        binaries = (binary, mongod, mongos)
        identities = {p.name: targets.binary_id(p) for p in binaries}
        counts = campaign(Path(directory), mongod, mongos, binary, plans, records)
        if identities != {p.name: targets.binary_id(p) for p in binaries}:
            raise RuntimeError("DNS deployment binaries changed during validation")
    if (spec, harness) != (contract.contract_id(), contract.harness_id()):
        raise RuntimeError("specification or harness changed during DNS discovery")
    total = sum(counts.values(), Counter())
    if len(counts) != 24 or total["programs"] != 4 * len(list(instances(plans))):
        raise Violation("incomplete DNS discovery campaign")
    return {"specSHA256": spec, "harnessSHA256": harness, "manifestSHA256": hashlib.sha256(manifest.encode()).hexdigest(),
            "binarySHA256": identities, "mongodb": server, "driver": sources.C_DRIVER["version"], "wheels": wheels,
            "total": total, "counts": counts}
