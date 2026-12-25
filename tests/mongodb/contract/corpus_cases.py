"""Closed inventory of the release BSON corpus, including its upstream skips."""

import json
import re
from collections import Counter


BASE = "src/libbson/tests"
TEST = BASE + "/test-bson-corpus.c"
GROUPS = ("valid", "decodeErrors", "parseErrors")
DECLARATIONS = {"bson.h": ("init_static", "as_canonical_extended_json", "as_relaxed_extended_json", "new_from_json"),
                "bson-decimal128.h": ("decimal128_from_string",)}


def skipped(root):
    text = (root / TEST).read_text()
    section = text.split("SKIPPED_CORPUS_TESTS[] = {", 1)[1].split("{0}", 1)[0]
    cases = {}
    issue = None
    for line in section.splitlines():
        if match := re.search(r"CDRIVER-[0-9]+", line):
            issue = match[0]
        if match := re.match(r'\s*\{"([^"]+)", "([^"]+)"\}', line):
            title = match[2].encode("ascii").decode("unicode_escape").encode("latin1").decode("utf8")
            cases[match[1], title] = issue
    if len(cases) != 9 or None in cases.values():
        raise ValueError("unexpected release exclusions")
    return cases


def check(row):
    if row["group"] == "decodeErrors":
        bytes.fromhex(row["bson"])
    elif row["group"] == "parseErrors":
        if row["type"] in ("0x00", "0x05"):
            # Reject syntax mistakes masquerading as Extended JSON errors.
            json.loads(row["string"])
        elif row["type"] != "0x13":
            raise ValueError("unreviewed parse error type")
    else:
        if type(row.get("lossy", False)) is not bool or not row["canonical_bson"] or not row["canonical_extjson"]:
            raise ValueError("invalid valid-case fields")
        for key in ("canonical_bson", "degenerate_bson", "converted_bson"):
            if key in row:
                raw = bytes.fromhex(row[key])
                if len(raw) < 5 or len(raw) != int.from_bytes(raw[:4], "little") or raw[-1]:
                    raise ValueError("bad fixture document length")
        for key in ("canonical_extjson", "degenerate_extjson", "converted_extjson", "relaxed_extjson"):
            if key in row:
                json.loads(row[key])
        if ("converted_bson" in row) != ("converted_extjson" in row):
            raise ValueError("only part of a deprecated conversion pair")


def extract(root):
    exclusions = skipped(root)
    files = sorted((root / BASE / "json/bson_corpus").glob("*.json"))
    rows = []
    for path in files:
        text = path.read_text()
        doc = json.loads(text)
        labels = [(text.count("\n", 0, m.start()) + 1, json.JSONDecoder().raw_decode(text, m.end())[0])
                  for m in re.finditer(r'"description"\s*:\s*', text)]
        if labels.pop(0)[1] != doc["description"] or set(doc) - {"description", "bson_type", "test_key", "deprecated", *GROUPS}:
            raise ValueError(f"unrecognized corpus file {path.name}")
        for group in (k for k in doc if k in GROUPS):
            for index, item in enumerate(doc[group]):
                line, description = labels.pop(0)
                if description != item["description"]:
                    raise ValueError("misaligned corpus entry")
                row = {"source": "libmongoc/" + str(path.relative_to(root)), "line": line,
                       "suite": path.stem, "type": doc["bson_type"], "group": group, "index": index,
                       "deprecated": doc.get("deprecated", False),
                       "releaseSkip": exclusions.get((doc["description"], description)), **item}
                check(row)
                rows.append(row)
        if labels:
            raise ValueError("unaccounted descriptions")
    if (len(files) != 34 or Counter(r["group"] for r in rows) != dict(zip(GROUPS, (737, 76, 182)))
            or len({r["type"] for r in rows}) != 22 or sum(bool(r["releaseSkip"]) for r in rows) != 9):
        raise ValueError("unexpected BSON corpus scope")
    return rows
