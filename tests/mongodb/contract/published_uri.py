"""Recover the C driver's non-unified connection string inputs and skip locations."""

from collections import defaultdict
import json
import re


RUNNER = "src/libmongoc/tests/test-mongoc-connection-uri.c"


def departures(case):
    """Keep the published predicates even when the C runner makes exceptions."""
    if not case["valid"]:
        return []
    text = case["uri"]
    issues = []
    if "." in ((case.get("auth") or {}).get("db") or ""):
        issues.append("dotted")
    if (any(s in text for s in ("=invalid", "heartbeatFrequencyMS=-2", "w=-2", "wTimeoutMS=-2",
                                "zlibCompressionLevel=-2", "zlibCompressionLevel=10", "srvMaxHosts=-1",
                                "srvMaxHosts=foo")) or "mongodb+srv" not in text and "srvServiceName=customname" in text):
        issues.append("eager")
    if "CANONICALIZE_HOST_NAME:none" in text or "CANONICALIZE_HOST_NAME:forward" in text:
        issues.append("canonical")
    if "TOKEN_RESOURCE:mongodb://host1%2Chost2" in text:
        issues.append("token")
    if re.search(r"(?:connectTimeoutMS|localThresholdMS|serverSelectionTimeoutMS|socketTimeoutMS)=-[1-9]", text):
        issues.append("negative")
    return issues


def cases(path):
    raw = path.read_text()
    parsed = json.loads(raw)
    if set(parsed) != {"tests"} or not isinstance(parsed["tests"], list):
        raise ValueError(f"unexpected URI test container {path}")
    offset = raw.index("[") + 1
    for i, case in enumerate(parsed["tests"]):
        start = raw.index("{", offset)
        value, offset = json.JSONDecoder().raw_decode(raw, start)
        if value != case or type(case["valid"]) is not bool or type(case["uri"]) is not str:
            raise ValueError(f"invalid URI fixture {path} at index {i}")
        if case.keys() - {"description", "uri", "comment", "valid", "warning", "auth", "options",
                          "credential", "hosts"}:
            raise ValueError(f"unknown URI assertion in {path}")
        yield i, raw.count("\n", 0, start) + 1, raw.count("\n", 0, offset) + 1, case


def extract(root):
    source = root / RUNNER
    runner = source.read_text()
    groups = re.findall(r'install_json_test_suite\(suite, JSON_DIR, "([\w/-]+)", &test_connection_uri_cb\)', runner)
    if sorted(groups) != ["auth/legacy", "connection_uri", "uri-options"]:
        raise ValueError("check the C driver's URI suite registrations")
    skip = defaultdict(list)
    pattern = r'\{\.description = "([^"]+)",\s*\.reason = "([^"]+)"\}'
    for match in re.finditer(pattern, runner):
        skip[match[1]].append({"line": runner.count("\n", 0, match.start()) + 1, "reason": match[2]})
    if len(skip) != 22 or sum(map(len, skip.values())) != 23:
        raise ValueError("review changes to the C driver's URI exclusions")
    seen = set()
    base = source.parent / "json"
    for group in sorted(groups):
        for path in sorted((base / group).rglob("*.json")):
            for i, first, last, case in cases(path):
                title = case["description"]
                seen.add(title)
                yield {"suite": path.relative_to(base).as_posix(), "index": i, "first": first, "last": last,
                       "skip": skip.get(title, []), "exceptions": departures(case),
                       **{k: v for k, v in case.items() if k not in ("comment", "description")}}
    if skip.keys() - seen:
        raise ValueError("unmatched URI skip in the pinned C driver")
