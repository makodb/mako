"""Record the backoff decisions between retried read and write attempts."""

import argparse
from contextlib import redirect_stdout
from datetime import datetime, timezone
import json
from pathlib import Path
import shutil
import sys
import tempfile
from unittest.mock import patch

import backoff
import contract
import contract_export
import driver
from mongo80 import retry_sequences
import run
import sources


SPEC = "a0a3ee8a6e58462519edb0b814bd0f8fef0ba43a9131475fc4dc14408e247651"
HARNESS = "1b392724c8c76953d6e229a4d34ed57bfc688f1720ce88e442c6e878c9a19807"
COUNT = 5

# The C test hook is shared with the consecutive-insert observer.
# Give only the application client a fixed source. The controller
# intervenes on a separate connection after the first failure.
START = '        monitor.attempts = oidc || bson_has_field(req, "observeAttempts");'
ARM = """
        if (monitor.attempts) {
            if (actor != actors || !actor->client || !bson_has_field(req, "afterAttempt")) exit(2);
            sample = 1;
            draws = 0;
            _mongoc_client_set_jitter_source(actor->client, _mongoc_jitter_source_new(fixed_jitter));
        }
"""
EVENT = "    if ((!monitor->attempts && !monitor->router) || !monitor->metadata) return;"
TRACK = """
    if (!strcmp(phase, "started")) {
        int op = !strcmp(name, "find") ? 0 : !strcmp(name, "insert") ? 1 : -1;
        if (op < 0) exit(2);
        int64_t stamp = bson_get_monotonic_time();
        FILE *out = fopen(getenv("MONGO_BACKOFF_SAMPLE"), "a");
        if (!out || fprintf(out, "%d %d %lld\\n", op, draws, (long long)stamp) < 0 || fclose(out)) exit(2);
    }
"""


def timed_adapter(tmp):
    root = Path(tmp) / "observer"
    root.mkdir()
    for pattern in ("*.h", "*.c"):
        for file in driver.HOME.glob(pattern):
            shutil.copyfile(file, root / file.name)
    entry = root / "driver.c"
    source = entry.read_text()
    for anchor, code in (('#include "driver.h"\n', backoff.HOOK), (START, ARM), (EVENT, TRACK)):
        if source.count(anchor) != 1:
            raise ValueError("unexpected adapter")
        source = source.replace(anchor, anchor + code)
    entry.write_text(source)
    with patch.object(driver, "HOME", root):
        return driver.compile_adapter(tmp, True)


def schedules(group):
    base = group[0]
    programs = []
    for rule in (retry_sequences.READ_LIMIT, retry_sequences.WRITE_LIMIT):
        program, = (p for p in group if any(rule in step.rules for step in p.steps))
        programs.append(program)
    return [base, *programs]


def metadata(plans):
    if contract.contract_id() != SPEC or contract.harness_id() != HARNESS:
        raise ValueError("use the pinned contract and observer")
    return {"specSHA256": SPEC, "harnessSHA256": HARNESS, "archiveSHA256": sources.C_DRIVER["sha256"],
            "histories": contract_export.verify([(None, p, ()) for p in plans]),
            "stepsPerPair": sum(len(p.steps) for p in plans),
            "fields": ["operation", "draws", "sinceFirstStartUS"], "operations": ["find", "insert"]}


def relative(rows):
    if len(rows) != 6:
        raise ValueError("each command requires three started events")
    return [[op, draws, t - rows[i - i % 3][2]] for i, (op, draws, t) in enumerate(rows)]


def verify(meta, data):
    if set(data) != set(meta) | {"startUTC", "samples"} or any(data[k] != v for k, v in meta.items()):
        raise ValueError("backoff test metadata")
    if datetime.fromisoformat(data["startUTC"]).tzinfo is None or len(data["samples"]) != COUNT:
        raise ValueError("missing start time or trials")
    for i, rows in enumerate(data["samples"]):
        if len(rows) != 6 or any(type(row) is not list or len(row) != 3 or
                                 any(type(n) is not int for n in row) for row in rows):
            raise ValueError(f"invalid attempt data in trial {i}")
        for op in (0, 1):
            group = rows[op * 3:op * 3 + 3]
            if [r[:2] for r in group] != [[op, 0], [op, 1], [op, 1]]:
                raise ValueError(f"wrong jitter source calls in trial {i}")
            # Unit jitter and attempt one give a 200 ms delay. Only set a
            # lower bound. Server selection and the callback can take time.
            first, second, third = (r[2] for r in group)
            if first != 0 or not 195000 <= second <= third:
                raise ValueError(f"inconsistent start times in trial {i}")
    return len(data["samples"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--measure", action="store_true")
    action.add_argument("--verify", type=Path)
    args = parser.parse_args()
    plans = schedules(run.selected("retry-sequences", None))
    meta = metadata(plans)
    if args.verify:
        print("Verified pairs", verify(meta, json.loads(args.verify.read_text())))
        return
    data = dict(meta, samples=[], startUTC=datetime.now(timezone.utc).isoformat())
    with redirect_stdout(sys.stderr), tempfile.TemporaryDirectory(dir=sources.CACHE) as tmp:
        adapter = timed_adapter(tmp)
        for _ in range(COUNT):
            data["samples"].append(relative(backoff.trial(tmp, adapter, plans)))
    verify(meta, data)
    print(json.dumps(data, sort_keys=True, indent=2))


if __name__ == "__main__":
    main()
