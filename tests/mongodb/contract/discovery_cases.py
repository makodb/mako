"""Cross-reference the upstream SDAM files and C release fixtures before compilation."""

from collections import Counter
import json
import re

from mongo80.terms import require

SOURCE = "drivers/server-discovery-and-monitoring/tests/"
RELEASE = "src/libmongoc/tests/json/server_discovery_and_monitoring/"


def comparable(doc):
    """Only these differences between the two published RS editions have been reviewed."""
    from copy import deepcopy
    copy = deepcopy(doc)
    for phase in copy["phases"]:
        for _, reply in phase.get("responses", []):
            if reply.get("maxWireVersion") in (7, 16, 25):
                reply["maxWireVersion"] = "version"
        for server in phase["outcome"].get("servers", {}).values():
            if "error" in server:
                require(server["error"] in ("primary marked stale due to discovery of newer primary",
                                            "primary marked stale due to electionId/setVersion mismatch"),
                        "SDAM diagnostic changes")
                del server["error"]
    return copy


def rows(docs, root):
    locked = {k.removeprefix(SOURCE): json.loads(text) for k, text in docs.items()
              if k.startswith(SOURCE) and k.endswith(".json")}
    folder = root / RELEASE
    local = {p.relative_to(folder).as_posix(): json.loads(p.read_bytes()) for p in folder.rglob("*.json")}
    require(len(locked) == 222 and len(local) == 243 and locked.keys() <= local.keys(), "SDAM path inventory")
    output = []
    for path, release in sorted(local.items()):
        group = path.split("/")[0]
        spec = locked.get(path)
        identity = {"source": SOURCE + path if spec else None, "release": RELEASE + path,
                    "equal": spec == release, "group": group}
        if group in ("unified", "integration"):
            if group == "unified" and spec != release:
                require(path == "unified/rediscover-quickly-after-step-down.json"
                        and spec["schemaVersion"] == "1.30" and release["schemaVersion"] == "1.4"
                        and spec["runOnRequirements"][0].get("dsc") == "forbid", "review SDAM unified delta")
                normalized = json.loads(json.dumps(spec))
                del normalized["runOnRequirements"][0]["dsc"]
                normalized["schemaVersion"] = "1.4"
                require(normalized == release, "changed unified test content")
            output.append({**identity, "version": "release", "cases": len(release["tests"])})
            continue
        if spec and spec != release:
            require(group == "rs" and comparable(spec) == comparable(release), "review SDAM edition " + path)
        for version, doc in (("spec", spec), ("release", release)):
            if not doc or (version == "release" and identity["equal"]):
                continue
            name = version + "-" + re.sub("[^a-zA-Z0-9_-]", "-", path.removesuffix(".json"))
            skip = "Pre-4.2" in doc["description"]
            require(not skip or not spec and path.startswith("errors/pre-42-"), "C release version gate")
            require(set(doc) == {"description", "uri", "phases"}, "unexpected SDAM input")
            output.append({**identity, "version": version, "name": name, "skip": skip, **doc})
    active = [r for r in output if r.get("skip") is False]
    require(Counter(r["version"] for r in active) == {"spec": 186, "release": 14}
            and len({r["name"] for r in active}) == 200 and sum(len(r["phases"]) for r in active) == 442
            and sum(r.get("skip", False) for r in output) == 8, "SDAM phase coverage")
    return output
