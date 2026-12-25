"""Derive the public availability table from published topology states."""

from dataclasses import replace

from . import discovery_phases as phases, library
from .driver_runtime import call
from .terms import Bag, require

MODES = ("default", "primary", "primaryPreferred", "secondary", "secondaryPreferred", "nearest")
TAGGABLE = MODES[2:]
OWNED = "client.sdam_owned"
KNOWN = "client.sdam_known"
RELEASE = "client.sdam_dispose"
WRITE = "client.sdam_write"
READ = "client.sdam_read"
TAG = "client.sdam_read_tagged"
LIMIT = "client.sdam_incompatible"
API = "topology_description_"


def states(rows):
    """Use one published prefix per type, role multiset and declared compatibility."""
    groups = {}
    for row in rows:
        if row.get("skip") is not False or row["group"] == "monitoring":
            continue
        for end, phase in enumerate(row["phases"], 1):
            td = phase["outcome"]
            roles = tuple(sorted(v["type"] for v in td["servers"].values()))
            prefix = {"phases": [phases.inputs(p) for p in row["phases"][:end]]}
            key = (td["topologyType"], roles, td.get("compatible"), incompatible(prefix, td))
            rank = (row["version"] != "spec", end, row["name"])
            if key not in groups or rank < groups[key][0]:
                groups[key] = rank, row
    for (_, end, name), row in sorted(groups.values(), key=lambda pair: pair[0]):
        prefix = [phases.inputs(p) for p in row["phases"][:end]]
        require(all("tags" not in r["hello"] or "makoAbsent" not in r["hello"]["tags"]
                    for p in prefix for r in p["replies"]), "SDAM tag must be absent")
        yield f"{name}-{end}", {"uri": row["uri"], "phases": prefix}, row["phases"][end - 1]["outcome"]


def incompatible(fixture, td):
    """The C release requires an overlap with wire versions 9 to 29."""
    if td["topologyType"] == "LoadBalanced":
        return False
    replies = {r["from"].lower(): r["hello"] for p in fixture["phases"] for r in p["replies"]}
    for address, sd in td["servers"].items():
        if sd["type"] in ("Unknown", "PossiblePrimary"):
            continue
        hello = replies[address.lower()]
        if hello.get("minWireVersion", 0) > 29 or hello.get("maxWireVersion", 0) < 9:
            return True
    return False


def available(td, mode, *, tagged=False):
    """Interpret the SDAM table without consulting a selected server."""
    kind = td["topologyType"]
    require(kind in phases.TYPES and mode in (*MODES, "write") and (not tagged or mode in TAGGABLE),
            "valid topology query")
    roles = {s["type"] for s in td["servers"].values()}
    if kind == "Unknown":
        return False
    if kind == "LoadBalanced":
        return True
    if kind in ("Single", "Sharded"):
        return bool(roles - {"Unknown", "PossiblePrimary"})
    primary = "RSPrimary" in roles
    secondary = "RSSecondary" in roles
    if mode in ("default", "primary", "write"):
        return primary
    if mode == "secondary":
        return secondary and not tagged
    if mode == "nearest":
        return (primary or secondary) and not tagged
    # Both preferred modes can choose an untagged primary. Only a secondary must match the tag.
    return primary or (secondary and not tagged)


def observe(fixture):
    return call(API + "new_copy", OWNED, True, discoveryFixture=fixture)


def probe(method, rule, value=None, **fields):
    return call(method, rule, value, topologyProbe=True, **fields)


def close():
    return probe(API + "destroy", RELEASE)


def inspect(name, fixture, td):
    """Membership excludes Unknown. A PossiblePrimary is known but unavailable."""
    known = [{"address": address, "type": desc["type"]} for address, desc in td["servers"].items()
             if desc["type"] != "Unknown"]
    return library.program("members-" + name, observe(fixture),
                           probe(API + "type", OWNED, td["topologyType"]),
                           probe(API + "get_servers", KNOWN, Bag(known)), close(),
                           probe("server_descriptions_destroy_all", RELEASE))


def queries(td):
    yield "write", probe(API + "has_writable_server", WRITE, available(td, "write"))
    for mode in MODES:
        for tagged in ((False, True) if mode in TAGGABLE else (False,)):
            label = mode + ("-tagged" if tagged else "")
            yield label, probe(API + "has_readable_server", TAG if tagged else READ,
                               available(td, mode, tagged=tagged), mode=mode, tagged=tagged)


def alternative(plan, rule, address, field, value):
    """Replace only the field independently specified by the C source."""
    init, step, cleanup = plan.steps
    view = step.expect.fields["description"]
    servers = view.fields["servers"]
    server = servers[address]
    member = replace(server, fields={**server.fields, field: value})
    state = replace(view, fields={**view.fields, "servers": {**servers, address: member}})
    response = replace(step.expect, fields={**step.expect.fields, "description": state})
    return replace(plan, name=plan.name + "_261", steps=(init, replace(step, rules=(rule,), expect=response), cleanup))


def release_states(rows):
    for row in rows:
        if row.get("skip") is not False or row["group"] not in ("errors", "rs"):
            continue
        for phase, plan in zip(row["phases"], phases.programs(row), strict=True):
            servers = phase["outcome"]["servers"]
            for address, sd in servers.items():
                if "error" in sd:
                    if sd["error"] == "primary marked stale due to discovery of newer primary":
                        value = ""
                    else:
                        require(sd["error"] == "primary marked stale due to electionId/setVersion mismatch",
                                "unknown primary error")
                        value = "member's setVersion or electionId is stale"
                    yield alternative(plan, "client.sdam_diagnostic_261", address, "error", value)
            lost = [e["address"] for e in phase.get("applicationErrors", []) if e["type"] == "network"]
            lost.extend(address for address, hello in phase.get("responses", []) if not hello)
            for address in lost:
                if servers[address].get("topologyVersion", False) is None:
                    # A null hello takes the invalidation path before the token reset.
                    previous, _ = plan.steps[1].request["discoveryFixture"]["phases"][-2:]
                    hello, = [p["hello"] for p in previous["replies"] if p["from"] == address]
                    yield alternative(plan, "client.sdam_version_261", address, "topologyVersion",
                                      hello["topologyVersion"])


def histories(rows):
    results = list(release_states(rows))
    for name, fixture, td in states(rows):
        results.append(inspect(name, fixture, td))
        base = "availability-" + name
        if not incompatible(fixture, td):
            results.append(library.program(base, observe(fixture), *(step for _, step in queries(td)), close()))
            continue
        # Isolate queries where the role table and the C wire check may disagree.
        for label, step in queries(td):
            original = library.program(base + "-" + label, observe(fixture), step, close())
            results.append(original)
            if step.expect.fields["value"]:
                other = replace(step, rules=(LIMIT,), expect=replace(
                    step.expect, fields={**step.expect.fields, "value": False}))
                results.append(replace(original, name=original.name + "_261",
                                       steps=(*original.steps[:2], other, *original.steps[3:])))
    return results
