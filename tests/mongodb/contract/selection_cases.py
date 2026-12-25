"""Index the upstream snapshots and their counterparts in the C driver release."""

from collections import Counter
import json
from pathlib import Path
import re

from mongo80 import server_choice as model
from mongo80.terms import require


def rows(docs, root):
    output = []
    for source, text in sorted(docs.items()):
        if not source.endswith(".json") or not source.startswith((model.STALE, model.SELECTION)):
            continue
        if source.startswith(model.STALE):
            folder, key, family = "max_staleness", source.removeprefix(model.STALE), "staleness"
        else:
            folder, key = "server_selection", source.removeprefix(model.SELECTION)
            family = {"server_selection": "selection", "in_window": "window", "rtt": "rtt"}.get(key.split("/")[0])
            if not family:
                continue
        release = "src/libmongoc/tests/json/" + folder + "/" + key
        other = (root / release).read_text()
        upstream = json.loads(text)
        row = json.loads(other)
        require(other == text or family == "staleness" and
                json.loads(other.replace('"maxWireVersion": 6', '"maxWireVersion": 21')) == upstream,
                "review C selection fixture divergence")
        for version, spec in (("spec", upstream), ("c", row)):
            if version == "c" and other == text:
                continue
            label = re.sub(r"[^a-zA-Z0-9_-]", "-", Path(key).with_suffix("").as_posix())
            item = {"source": source, "release": release, "family": family, "version": version,
                    "name": "-".join((family, version, label)), "identical": other == text}
            if family in ("selection", "staleness"):
                expected = model.published(spec)
                inputs = {k: v for k, v in spec.items() if k not in ("suitable_servers", "in_latency_window", "error")}
                require(not set(inputs) - {"topology_description", "read_preference", "deprioritized_servers",
                                           "operation", "heartbeatFrequencyMS"}, "unexpected selection fields")
                require(model.decide(inputs) == expected, "published selection " + source)
            elif family == "rtt":
                inputs = {k: spec[k] for k in ("avg_rtt_ms", "new_rtt_ms")}
                expected = spec["new_avg_rtt"]
            else:
                inputs = {k: spec[k] for k in ("topology_description", "mocked_topology_state", "iterations")}
                expected = spec["outcome"]
            output.append({**item, "input": inputs, "expected": expected})
    require(Counter(r["family"] for r in output) == {"selection": 88, "staleness": 62, "rtt": 7, "window": 8}
            and len({r["name"] for r in output}) == len(output), "reconcile expected selection families")
    return output
