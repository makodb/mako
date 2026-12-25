"""Reconcile isolated repeat evidence with a frozen reference selection, without changing its totals."""

import argparse
from datetime import datetime
import json
from pathlib import Path
import re

from reference_findings import require, revision_files, specification, verify_unchecked


def reconcile(audit, focus, commit, files):
    require((commit, audit["specSHA256"], audit["harnessSHA256"])
            == (focus["revision"], focus["contract"], focus["harness"]), "mixed repeat revisions")
    specification(files, audit)
    histories = dict(line.split("  ", 1)[::-1] for line in files["histories.sha256"].decode().splitlines())
    original, = [s for s in audit["suites"] if s["reportSHA256"] == focus["originalReportSHA256"]]
    require(original["target"] == "mongodb" and focus["originalUTC"] == original["timeUTC"],
            "wrong repeat source")
    verify_unchecked(original, histories)
    failures = {(f["history"], f["step"]): f for f in original["failures"]}
    hashes = {s["reportSHA256"] for s in audit["suites"]}
    lengths = {}
    total = independent = 0
    for row in focus["reruns"]:
        name = row["history"]
        digest = row["reportSHA256"]
        require(re.fullmatch("[a-f0-9]{64}", digest) and digest not in hashes and name not in lengths
                and datetime.fromisoformat(row["timeUTC"]) > datetime.fromisoformat(original["timeUTC"])
                and histories[name] == row["historySHA256"], "repeated or stale history")
        hashes.add(digest)
        prior = failures[name, row["originalStep"]]
        require((prior["type"], prior["command"], prior.get("continued", False))
                == (row["originalType"], row["originalCommand"], row["originalContinued"]),
                "wrong original position")
        steps = row["steps"]
        length = row["historySteps"]
        require(row["scheduled"] >= 1 and 1 <= prior["step"] <= length <= steps["total"] == steps["passed"]
                and all(steps[k] == 0 for k in ("blocked", "failed", "unconfirmed", "uncheckedAfterFailure")),
                "incomplete repeat")
        lengths[name] = length
        total += steps["total"]
        for probe in row["independent"]:
            require(probe["matched"] is False and probe["history"] == name
                    and 1 <= probe["step"] <= length, "invalid repeat comparison")
            independent += 1
        require(row["verdict"] == ("public-difference" if row["independent"] else "passed"),
                "wrong repeat verdict")
    withheld = {(p["history"], p["step"]) for p in original.get("uncheckedPositions", [])}
    repeated = {(r["history"], i) for r in focus["reruns"] if not r["originalContinued"]
                for i in range(r["originalStep"] + 1, r["historySteps"] + 1)}
    require(withheld == repeated and lengths, "repeat lengths disagree with unchecked positions")
    return {"primaryStepsIncludingSetup": total, "repeatedHistories": len(lengths),
            "previouslyUnchecked": len(withheld), "independentDifferences": independent}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("audit", type=Path)
    parser.add_argument("reruns", type=Path)
    parser.add_argument("--revision", required=True)
    args = parser.parse_args()
    commit, files = revision_files(args.revision)
    summary = reconcile(json.loads(args.audit.read_bytes()), json.loads(args.reruns.read_bytes()), commit, files)
    print(json.dumps(summary, sort_keys=True))


if __name__ == "__main__":
    main()
