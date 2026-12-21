"""Drive documented operator inputs through the public collection API."""

from dataclasses import replace

from .client import Client
from .terms import require


# Explicitly select read-only histories. New writes or unsupported controls
# must get their own transitions before entering this driver profile.
PIPELINES = (
    "boolean", "conditional", "powers", "array_selections", "transform",
    "array_null", "object_types", "scope", "object_merge", "promotion",
    "array_ops", "ascii_legacy", "truth_values", "numeric_casts",
    "objectid_cast", "sequence", "totals", "group_selections", "window_ranks",
)


def pipelines(histories):
    """Share input syntax only. Recompute every cursor from the client's state."""
    selected = {"aggregate-" + name for name in PIPELINES}
    found = set()
    for h in histories:
        if h.name not in selected:
            continue
        require(h.name not in found and h.profile == "standalone", "unique local pipeline workload")
        found.add(h.name)
        seed, *queries, read = h.steps
        collection = seed.request.get("insert")
        require(collection and queries and seed.sequence in (None, "documents")
                and set(seed.request) == {"insert", "documents", "$db"}
                and read.request == {"find": collection, "sort": {"_id": 1}, "$db": "contract"}
                and all(s.request["$db"] == "contract" and not (
                    s.flags or s.pending or s.review or s.reopen_before or s.start_before or s.on_member
                ) for s in h.steps), "single collection, ordinary input and sorted readback")
        client = Client("operator_" + h.name.removeprefix("aggregate-"))
        client.insert(seed.request["documents"], many=True)
        for step in queries:
            cmd = step.request
            require(not step.sequence and cmd.get("aggregate") == collection and cmd.get("cursor") == {}
                    and "pipeline" in cmd and not set(cmd) - {"aggregate", "cursor", "pipeline", "$db", "let"},
                    "ordinary read pipeline with optional command variables")
            opts = {"let": cmd["let"]} if "let" in cmd else {}
            for wrapped in (False, True):
                client.aggregate(cmd["pipeline"], wrapped=wrapped, **opts)
                call = client.calls[-1]
                client.calls[-1] = replace(call, rules=(*call.rules, "client.operator_pipeline"))
        client.find({}, sort={"_id": 1})
        yield client.finish()
    require(found == selected, "all declared operator inputs are present")
