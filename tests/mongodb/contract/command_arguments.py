"""Check the first BSON element independently of option and reply fields."""

from collections import Counter

from mongo80 import command_aliases, fields, hello_fields, idl_inputs, member_discovery, syntax
import matrix


def identify(name, entry):
    """Each current page must identify exactly one source for the command value."""
    manual = f"manual/reference/command/{name}.txt"
    matches = []
    for field in entry["fields"]:
        if field["role"] == "argument":
            matches.append({"via": "table", "source": field.get("source", manual), "line": field["line"],
                            "path": field["path"], "form": field.get("effectiveType", field["typeLabel"])})
    page = entry.get("syntax", {})
    for key in ("inputs", "alternate"):
        for slot in page.get(key, ()):
            if slot["path"] == name:
                matches.append({"via": key, "source": slot.get("source", manual), "line": slot["line"],
                                "path": name, "form": slot["form"]})
    if (slot := entry.get("firstArgument")) and slot.get("via", "supplement") == "supplement":
        matches.append({"via": "supplement", **slot})
    if entry["removed"] and not matches:
        return None
    if entry["removed"] or len(matches) != 1 or matches[0]["path"] != name or not matches[0]["form"]:
        raise ValueError(f"ambiguous or missing first argument for {name}")
    return matches[0]


def spelling(name, step):
    key = next(iter(step.request))
    if type(step) is command_aliases.Alias:
        valid = command_aliases.NAMES.get(key) == name
    elif type(step) is hello_fields.LegacyGreeting:
        valid = name == "hello" and key in ("isMaster", "ismaster")
    elif type(step) is member_discovery.Greeting:
        valid = name == "hello" and key in member_discovery.COMMANDS
    else:
        valid = key == name
    if not valid:
        raise ValueError(f"unexpected first key {key} for {name}")
    return key


def release_shape(record, key, value, types, scope):
    """Combine the namespace mode with the command's own alternative forms."""
    mode = record.get("namespace", record["kind"])
    if mode == "ignored":
        return "ignored"
    if mode == "manual" or mode == "options" and type(value) is not dict:
        return "noDeclaration"
    if mode == "type":
        expr = record["argument"]
    elif mode == "options":
        expr = record["symbol"]
    elif mode == "request":
        field, = [f for f in types[record["symbol"]]["fields"] if f["name"] == key]
        return idl_inputs.domain(field, value, types, scope).name.lower()
    elif mode in ("concatenate_with_db", "concatenate_with_db_or_uuid"):
        if record["command"] in ("aggregate", "checkMetadataConsistency") and fields.compatible("integer one", value):
            return "collectionless"
        expr = "string" if mode == "concatenate_with_db" else {"variant": ["string", "uuid"]}
    else:
        raise ValueError(f"unknown command argument mode {mode}")
    return idl_inputs.matches(expr, value, types, scope).name.lower()


def inspect(record, entry, requests, audit, totals):
    name = record["command"]
    slot = identify(name, entry)
    if slot is None:
        return None
    counts, spellings = Counter(), Counter()
    outcomes, release, rejected = Counter(), Counter(), []
    via, form = slot["via"], slot["form"]
    for step, site in requests:
        key = spelling(name, step)
        value = step.request[key]
        scope = audit.scopes[site["history"], site["step"]]
        spellings[key] += 1
        outcome = matrix.outcome(step.expect)
        result = release_shape(record, key, value, audit.types, scope)
        release[result] += 1
        if result == "unresolved" or result == "outside" and outcome != "error":
            raise ValueError(f"{result} release argument for {name} in {site['history']}")
        check = fields.compatible if via == "table" else syntax.accepts
        valid = check(form, value)
        sentinel = name == "applyOps" and "restricted.apply" in step.rules
        if sentinel or step.invalid_type == name:
            if valid is not False or outcome != "error" or sentinel and not fields.compatible("integer one", value):
                raise ValueError(f"invalid first argument rejection for {name}")
            counts["malformed"] += 1
            rejected.append(site)
        elif valid is not True:
            raise ValueError(f"expected {form} as first argument for {name} in {site['history']}")
        else:
            counts["supplied"] += 1
            outcomes[outcome] += 1
    totals[via] += 1
    totals["witnessed"] += bool(counts["supplied"])
    totals["positive"] += bool(outcomes["ok"])
    totals.update(counts)
    totals.update(release)
    return {**slot, "spellings": dict(sorted(spellings.items())), "outcomes": dict(sorted(outcomes.items())),
            "release": dict(sorted(release.items())), "malformed": rejected}
