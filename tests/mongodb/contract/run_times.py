"""Elapsed time covered by local validation reports, without double-counting."""

from collections import Counter
from datetime import datetime, timezone
import json
import math
from statistics import median


# Priority is only for allocating overlaps. Independent durations do not sum.
PHASES = ("mongoAll", "mongoOther", "privateDriver", "otherTarget", "selectionAndAdapters",
          "offlineTests", "compilation")


def timestamp(text):
    result = datetime.fromisoformat(text)
    if result.tzinfo is None:
        raise ValueError("expected a timestamp with a time zone")
    return result.timestamp()


def duration(number):
    if type(number) not in (int, float) or not math.isfinite(number) or number < 0:
        raise ValueError("invalid duration")
    return number


def metadata(report):
    """Drop payloads immediately. Older reports have no separate phase timestamps."""
    target = report["target"]
    suite = report.get("suite", "unspecified")
    if type(target) is not str or type(suite) is not str:
        raise ValueError("missing selection")
    observed = timestamp(report["timeUTC"])
    live = timestamp(report.get("liveUTC", report["timeUTC"]))
    setup = timestamp(report.get("selectionUTC", report["timeUTC"]))
    if not setup <= observed <= live:
        raise ValueError("unexpected selection timeline")
    shared = duration(report.get("sharedPreparationSeconds", 0))
    seconds = duration(duration(report["secondsIncludingStartup"]) - shared)
    # A historical --case invocation may also say --suite all. The old
    # broad selections in this archive have thousands of unique plans.
    whole = report.get("wholeSuite", len(report.get("historySHA256", {})) >= 1000)
    if type(whole) is not bool:
        raise ValueError("invalid selection scope")
    if target == "mongodb":
        phase = "mongoAll" if suite == "all" and whole else "mongoOther"
    elif target == "driver-model":
        phase = "privateDriver"
    else:
        phase = "otherTarget"
    offline = report.get("offlineChecks")
    if not isinstance(offline, dict):
        offline = {}
    prep = duration(offline.get("preparationSeconds", 0))
    checks = duration(offline.get("seconds", 0))
    key = report.get("specSHA256"), report.get("harnessSHA256")
    times = [(phase, live, live + seconds), ("selectionAndAdapters", setup, live)]
    group = []
    if shared:
        stamp = report.get("sharedPreparationUTC")
        start = timestamp(stamp) if stamp else observed - shared
        group.append((("driver", key, stamp, shared), [("privateDriver", start, start + shared)]))
    if prep or checks:
        stamp = offline.get("preparationUTC")
        start = timestamp(stamp) if stamp else observed - prep - checks
        test = timestamp(offline["checksUTC"]) if "checksUTC" in offline else observed - checks
        group.append((("checks", key, stamp, prep, checks),
                      [("compilation", start, start + prep), ("offlineTests", test, test + checks)]))
    for token, _ in group:
        hash(token)
    legacy = "sharedPreparationUTC" not in report if target == "driver-model" else "liveUTC" not in report
    return observed, target, times, group, legacy


def union(intervals):
    total = 0
    last = float("-inf")
    for start, end in sorted(intervals):
        total += max(0, end - max(last, start))
        last = max(last, end)
    return total


def summarize(rows, left, right):
    if left >= right:
        raise ValueError("expected --since before --until")
    counts = Counter()
    historical = 0
    full = []
    seen = set()
    phases = {name: [] for name in PHASES}
    for _, target, direct, groups, legacy in sorted(rows, key=lambda row: row[0]):
        spans = list(direct)
        for key, intervals in groups:
            if key not in seen:
                seen.add(key)
                spans.extend(intervals)
        contributed = False
        for name, start, end in spans:
            if start < right and end > left and start < end:
                phases[name].append((max(left, start), min(right, end)))
                contributed = True
                if name == "mongoAll":
                    full.append(end - start)
        if contributed:
            counts[target] += 1
            historical += int(legacy)

    totals, combined, last = {}, [], 0
    for phase, intervals in phases.items():
        combined.extend(intervals)
        current = union(combined)
        totals[phase] = {"seconds": round(union(intervals), 3), "additionalSeconds": round(current - last, 3)}
        last = current
    return {"since": datetime.fromtimestamp(left, timezone.utc).isoformat(),
            "until": datetime.fromtimestamp(right, timezone.utc).isoformat(),
            "windowSeconds": round(right - left, 3), "coveredSeconds": round(last, 3),
            "unaccountedSeconds": round(max(0, right - left - last), 3),
            "reports": dict(sorted(counts.items())), "estimatedReports": historical,
            "broadSelections": len(full), "medianBroadSeconds": round(median(full), 3) if full else None,
            "phases": totals}


def report(root, since=None, until=None, saved_by=None):
    end = timestamp(until) if until else datetime.now(timezone.utc).timestamp()
    start = timestamp(since) if since else end - 86400
    if start >= end:
        raise ValueError("expected --since before --until")
    cutoff = timestamp(saved_by) if saved_by else None
    skipped, rows = 0, []
    for path in root.glob("*/*.json"):
        try:
            if cutoff is not None and path.stat().st_mtime > cutoff:
                continue
            rows.append(metadata(json.loads(path.read_bytes())))
        except (KeyError, TypeError, ValueError, OSError, OverflowError):
            skipped += 1
    return {**summarize(rows, start, end), "savedBy": saved_by, "unreadableReports": skipped}
