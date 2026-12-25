"""Replay only the URI diagnostic programs with libmongoc trace support."""

from collections import Counter
import tempfile

from mongo80 import dns_txt, uri_disclosure
from mongo80.terms import Violation
import contract
import contract_export
import driver
import driver_model
import sources
import targets


def observe(binary, plan, counts):
    if plan.name.startswith("dns_txt_"):
        values = driver.invoke_dns_txt(binary, plan)
    elif plan.name.startswith("uri_disclosure_"):
        values = driver.invoke_uri_disclosure(binary, plan)
    else:
        raise ValueError("trace replay limited to DNS TXT and disclosure fixtures")
    driver_model.check_calls(plan, values)
    for value in values:
        if "txt" in value:
            record = value["txt"]
            if record["tracing"] is not True:
                raise Violation("trace replay requires a trace-enabled libmongoc")
            counts["records"] += 1
            counts["traceMessages"] += sum(m["level"] == "trace" for m in record["logs"])
        if "result" in value:
            result = value["result"]
            counts["accepted" if result["accepted"] else "rejected"] += 1
            if "clientAccepted" in result:
                counts["clientRejections"] += 1
    counts["programs"] += 1
    counts["calls"] += len(values)


def replay(offline):
    spec, harness = contract.contract_id(), contract.harness_id()
    contract.compile_plans("all")
    cases = [case for key in (uri_disclosure.SUITE, dns_txt.SUITE)
             for case in driver_model.select_suites(key)[key]]
    hashes = contract_export.verify(cases)
    counts = Counter()
    with tempfile.TemporaryDirectory() as directory:
        binary = driver.compile_adapter(directory, offline, trace=True)
        identity = targets.binary_id(binary)
        for _, plan, _ in cases:
            observe(binary, plan, counts)
        if targets.binary_id(binary) != identity:
            raise RuntimeError("adapter changed during trace replay")
    if not counts["records"] or not counts["traceMessages"] or counts["programs"] != len(hashes):
        raise Violation("incomplete URI trace observations")
    if (spec, harness) != (contract.contract_id(), contract.harness_id()):
        raise RuntimeError("specification or harness changed during trace replay")
    return {"specSHA256": spec, "harnessSHA256": harness, "adapterSHA256": identity,
            "driver": sources.C_DRIVER["version"], "counts": dict(counts)}
