"""Check the paired duration in client backpressure prose test 1."""

import argparse
from contextlib import redirect_stdout
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
from unittest.mock import patch

import contract
import contract_export
import driver
from mongo80 import adaptive_retries
import run
import sources
import targets

# Only the adapter for this timed pair uses libmongoc's private jitter source.
HOOK = """
typedef struct _mongoc_jitter_source_t mongoc_jitter_source_t;
typedef double (*mongoc_jitter_source_generate_fn_t)(mongoc_jitter_source_t *);
mongoc_jitter_source_t *_mongoc_jitter_source_new(mongoc_jitter_source_generate_fn_t);
void _mongoc_client_set_jitter_source(mongoc_client_t *, mongoc_jitter_source_t *);

static int sample;
static int draws;
static double fixed_jitter(mongoc_jitter_source_t *source) {
    (void)source;
    draws++;
    return sample;
}
"""
CALL = "            ok = mongoc_collection_insert_one(coll, &doc, &opts, &reply, &error);"
BEGIN = """
            if (sample >= 2) exit(2);
            draws = 0;
            _mongoc_client_set_jitter_source(client, _mongoc_jitter_source_new(fixed_jitter));
            int64_t before = bson_get_monotonic_time();
"""
END = """
            int64_t elapsed = bson_get_monotonic_time() - before;
            FILE *out = fopen(getenv("MONGO_BACKOFF_SAMPLE"), "a");
            if (!out || fprintf(out, "%d %d %lld\\n", sample, draws, (long long)elapsed) < 0 || fclose(out)) exit(2);
            ++sample;
"""


def timed_adapter(tmp):
    root = Path(tmp) / "observer"
    root.mkdir()
    for pattern in ("*.h", "*.c"):
        for file in driver.HOME.glob(pattern):
            shutil.copyfile(file, root / file.name)
    entry = root / "driver.c"
    header = '#include "driver.h"\n'
    source = entry.read_text()
    if source.count(header) != 1 or source.count(CALL) != 1:
        raise ValueError("unexpected adapter")
    entry.write_text(source.replace(header, header + HOOK).replace(CALL, BEGIN + CALL + END))
    with patch.object(driver, "HOME", root):
        return driver.compile_adapter(tmp, True)


def trial(tmp, adapter, plans):
    file = Path(tmp) / "pair.txt"
    file.write_text("")
    report = run.empty_counts()
    with patch.dict(os.environ, MONGO_BACKOFF_SAMPLE=str(file)):
        run.run_group("mongodb", targets.mongodb_binary(True), plans[-1].profile, plans, report, adapter)
    if report["failures"] or report["blocked"] or report["passedSteps"] != sum(len(p.steps) for p in plans):
        raise ValueError(f"public checks failed {report['failures'][:1]}")
    return [list(map(int, line.split())) for line in file.read_text().splitlines()]

SPEC = "56728d67f88d8311ddc3e609d8c21cdc1ffb37dbcccfbc64958a8c4f914fd4cc"
HARNESS = "4bd17932734e37107cc510261cda0d3d31bacc5ddac54eacb45a98a73277cee6"
COUNT = 10


def metadata(plans):
    if contract.contract_id() != SPEC or contract.harness_id() != HARNESS:
        raise ValueError("use the pinned contract and observer")
    return {"specSHA256": SPEC, "harnessSHA256": HARNESS, "archiveSHA256": sources.C_DRIVER["sha256"],
            "histories": contract_export.verify([(None, p, ()) for p in plans]),
            "stepsPerPair": sum(len(p.steps) for p in plans), "fields": ["jitter", "draws", "durationUS"]}


def verify(meta, data):
    if set(data) != set(meta) | {"startUTC", "samples"} or any(data[k] != v for k, v in meta.items()):
        raise ValueError("backoff test metadata")
    if datetime.fromisoformat(data["startUTC"]).tzinfo is None:
        raise ValueError("missing timezone")
    if len(data["samples"]) != COUNT:
        raise ValueError("incomplete run")
    for i, pair in enumerate(data["samples"]):
        for value, row in zip((0, 1), pair, strict=True):
            if (len(row) != 3 or row[:2] != [value, 2] or any(type(n) is not int for n in row)
                    or row[2] < 0):
                raise ValueError(f"invalid jitter sample {i}")
        if abs(pair[1][2] - pair[0][2] - 600000) >= 600000:
            raise ValueError(f"unexpected duration for pair {i}")
    return len(data["samples"])


def measure(meta, plans):
    data = dict(meta, samples=[], startUTC=datetime.now(timezone.utc).isoformat())
    with tempfile.TemporaryDirectory(dir=sources.CACHE) as tmp:
        adapter = timed_adapter(tmp)
        for _ in range(COUNT):
            data["samples"].append(trial(tmp, adapter, plans))
    verify(meta, data)
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--measure", action="store_true")
    action.add_argument("--verify", type=Path)
    args = parser.parse_args()
    group = run.selected("adaptive-retries", None)
    program, = (p for p in group if adaptive_retries.selected(p) and p.index == 1)
    plans = [group[0], program]
    meta = metadata(plans)
    if args.verify:
        print("Verified pairs", verify(meta, json.loads(args.verify.read_text())))
    else:
        with redirect_stdout(sys.stderr):
            data = measure(meta, plans)
        print(json.dumps(data, sort_keys=True, indent=2))


if __name__ == "__main__":
    main()
