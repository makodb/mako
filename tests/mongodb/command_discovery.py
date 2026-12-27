"""Pin the full discovery surface and compare every advertised entry."""
import json
from pathlib import Path


def inventory():
    data = json.loads(Path(__file__).with_suffix(".json").read_text())
    for profile in ("direct", "router"):
        listed, missing = (data[profile][k] for k in ("listed", "missing"))
        if listed != sorted(set(listed)) or missing != sorted(set(missing)) or set(listed) & set(missing):
            raise ValueError(f"Inconsistent {profile} command inventory")
    return data


def assert_names(commands, profile, reference, extra=()):
    row = inventory()[profile]
    expected = set(row["listed"]).union(extra)
    if reference:
        expected.update(row["missing"])
    assert set(commands) == expected, (profile, reference, expected - set(commands), set(commands) - expected)
    return row["listed"]


def parameter_names(routed):
    from parameter_cases import CHECKS, NAMES, RUNTIME, TTL_NAMES, RESHARD, HISTORY, INTERVAL, LIFETIME

    excluded = set(TTL_NAMES).union(CHECKS, RESHARD, [HISTORY, INTERVAL, LIFETIME]) if routed else set()
    return [name for name in NAMES if name not in excluded], [name for name in RUNTIME if name not in excluded]


def compare(conn, profile, reference):
    from bson import BSON

    commands = conn.admin.command("listCommands")["commands"]
    names = assert_names(commands, profile, reference)
    result = []
    for key, available in zip(("getParameter", "setParameter"), parameter_names(profile == "router")):
        text = commands[key]["help"]
        reply = conn.admin.command({key: 1, "help": True})
        assert reply["help"] == f"help for: {key} {text}"
        supported = [line.strip() for line in text.split("supported:\n", 1)[1].splitlines() if line.startswith("  ")]
        if reference:
            assert set(available).issubset(supported)
        else:
            assert available == supported, (key, available, supported)
        commands[key]["help"] = "<validated parameter help>"
    for name in names:
        # Encoding catches changes to BSON type or field order as well as values.
        result.append((profile, name, BSON.encode(commands[name])))
    return result
