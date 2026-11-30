#!/usr/bin/env python3
"""Report tracked compatibility gaps. The final gate uses --require-complete."""
import argparse
from collections import Counter
import json
from pathlib import Path


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--require-complete", action="store_true")
    args = parser.parse_args()
    inventory = json.loads(Path(__file__).with_name("compatibility.json").read_text())
    statuses = Counter(entry["status"] for entry in inventory["commands"].values())
    query_statuses = Counter(entry["status"] for entry in inventory["query_operators"].values())
    allowed = {"pending", "partial", "verified", "out_of_scope"}
    if (statuses.keys() | query_statuses.keys()) - allowed:
        raise SystemExit("unknown compatibility status")
    for name, entry in list(inventory["commands"].items()) + list(inventory["query_operators"].items()):
        if entry["status"] == "verified" and not entry.get("evidence"):
            raise SystemExit(f"{name} has no verification evidence")
        if entry["status"] == "out_of_scope" and not entry.get("reason"):
            raise SystemExit(f"{name} has no scope justification")
    incomplete = (not inventory["inventory_audited"] or bool(inventory["remaining_inventories"])
                  or statuses["pending"] or statuses["partial"]
                  or query_statuses["pending"] or query_statuses["partial"]
                  or any(status != "verified" for status in inventory["protocol"].values())
                  or any(status != "verified" for status in inventory["deployment"].values()))
    if inventory["complete"] and incomplete:
        raise SystemExit("inventory claims complete support while gaps remain")
    print(json.dumps({"target": inventory["target"], "commands": dict(statuses),
                      "query_operators": dict(query_statuses),
                      "inventory_audited": inventory["inventory_audited"], "complete": not bool(incomplete)}, indent=2))
    if args.require_complete and incomplete:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
