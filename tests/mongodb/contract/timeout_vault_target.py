"""ClientEncryption uses only the local key printed in the driver prose test."""

import base64
import re

from mongo80 import timeout_vault as model
from mongo80.terms import Violation, check, same_pattern
import node_observer
import sources


PROSE = "drivers/client-side-operations-timeout/tests/README.md"
ENCRYPTION = "drivers/client-side-encryption/tests/README.md"


def master_key():
    """Use the published fixture without recording it in a command or report."""
    manifest = sources.manifest()
    keys = []
    for name in (PROSE, ENCRYPTION):
        text = sources.fetch((name, manifest[name]), True)
        key = re.search(r"LOCAL_MASTERKEY`?\s+refers to the following base64:\s+```text\n([^\n]+)", text)
        if key is None or len(base64.b64decode(key[1], validate=True)) != 96:
            raise ValueError("review public local provider fixture")
        keys.append(key[1])
    if len(set(keys)) != 1:
        raise ValueError("different local test fixtures")
    return keys[0]


def observe(ports, req, node):
    if node is None or not any(same_pattern(req, p.steps[0].request) for p in model.histories()):
        raise ValueError("unreviewed key vault deadline")
    return node_observer.execute(node, ports, {**req, "masterKey": master_key()})


def summarize(records, tasks, observed):
    plans = {p.name: p for p in tasks if getattr(p, "suite", None) == model.SUITE}
    passed = {name for name, _, _ in observed if name in plans}
    seen = set()
    for row in records:
        if (type(row) is not dict or set(row) != {"history", "sample"} or row["history"] not in plans
                or row["history"] in seen):
            raise ValueError("unexpected key vault deadline observation")
        name = row["history"]
        seen.add(name)
        data, step = row["sample"], plans[name].steps[0]
        if (type(data) is not dict or set(data) != set(step.expect)
                or any(type(data[k]) is not bool for k in ("ready", "timeout", "reopened"))
                or type(data["faults"]) is not int or data["faults"] < 0
                or type(data["subtypes"]) is not list
                or any(type(i) is not int or i < 0 or i > 255 for i in data["subtypes"])
                or type(data["events"]) is not list or any(c not in ("insert", "find", "other") for c in data["events"])):
            raise ValueError("invalid key vault deadline sample")
        try:
            check(plans[name].steps[0].expect, row["sample"], {})
            matched = True
        except Violation:
            matched = False
        if matched != (name in passed):
            raise ValueError("key vault deadline observation disagrees with verdict")
    if passed - seen:
        raise ValueError("missing key vault deadline observation")
    return records
