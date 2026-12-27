#!/usr/bin/env python3
"""Report tracked compatibility gaps. The final gate uses --require-complete."""
import argparse
from collections import Counter
import json
from pathlib import Path
from command_discovery import inventory as command_inventory


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--require-complete", action="store_true")
    parser.add_argument("--show-missing", action="store_true", help="Include missing listCommands names")
    args = parser.parse_args()
    inventory = json.loads(Path(__file__).with_name("compatibility.json").read_text())
    catalog = command_inventory()
    if catalog["version"] != inventory["reference_version"]:
        raise SystemExit("Command discovery and compatibility use different reference versions")
    discovery = {}
    for profile in ("direct", "router"):
        listed, missing = (catalog[profile][k] for k in ("listed", "missing"))
        discovery[profile] = {"listed": len(listed), "reference": len(listed) + len(missing),
                              "missing": len(missing), "missing_underscore_prefix": sum(n.startswith("_") for n in missing)}
        if args.show_missing:
            discovery[profile]["missing_names"] = missing
    categories = ("commands", "query_operators", "projection_operators", "expressions", "update_operators", "aggregation_stages", "group_accumulators")
    statuses = {category: Counter(entry["status"] for entry in inventory[category].values())
                for category in categories}
    allowed = {"pending", "partial", "verified", "out_of_scope"}
    if any(counts.keys() - allowed for counts in statuses.values()):
        raise SystemExit("unknown compatibility status")
    for category in categories:
        for name, entry in inventory[category].items():
            if entry["status"] == "verified" and not entry.get("evidence"):
                raise SystemExit(f"{category}: {name} has no verification evidence")
            if entry["status"] == "out_of_scope" and not entry.get("reason"):
                raise SystemExit(f"{category}: {name} has no scope justification")
    incomplete = (not inventory["inventory_audited"] or bool(inventory["remaining_inventories"])
                  or any(row["missing"] for row in discovery.values())
                  or any(counts["pending"] or counts["partial"] for counts in statuses.values())
                  or any(status != "verified" for status in inventory["protocol"].values())
                  or any(status != "verified" for status in inventory["deployment"].values()))
    if inventory["complete"] and incomplete:
        raise SystemExit("inventory claims complete support while gaps remain")
    absent = [name for name, entry in inventory["commands"].items()
              if entry.get("standalone") == "CommandNotFound"]
    for name in absent:
        if not inventory["commands"][name].get("evidence"):
            raise SystemExit(f"missing standalone discovery evidence for {name}")
    print(json.dumps({"target": inventory["target"], **{name: dict(counts) for name, counts in statuses.items()},
                      "listCommands": discovery,
                      "commands_absent_on_reference_standalone": len(absent),
                      "inventory_audited": inventory["inventory_audited"], "complete": not bool(incomplete)}, indent=2))
    if args.require_complete and incomplete:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
