"""Recover the C driver's non-unified connection string inputs and skip locations."""

from collections import defaultdict
import json
import re


RUNNER = "src/libmongoc/tests/test-mongoc-connection-uri.c"


def option_types(root):
    """Recover the public spelling and the four overlapping C predicates."""
    base = root / "src/libmongoc/src/mongoc"
    header = (base / "mongoc-uri.h").read_text()
    source = (base / "mongoc-uri.c").read_text()
    options = {}
    for n, line in enumerate(header.splitlines(), start=1):
        match = re.fullmatch(r'#define (MONGOC_URI_\w+) "([a-z0-9]+)"', line)
        if match:
            if match[1] in options or match[2] != match[1][len("MONGOC_URI_"):].lower():
                raise ValueError(f"unexpected option macro at mongoc-uri.h:{n}")
            options[match[1]] = {"option": match[2], "line": n, "types": []}
    if len(options) != 51:
        raise ValueError("review the exported URI option spellings")
    for kind in ("int64", "int32", "bool", "utf8"):
        body = re.search(r"^mongoc_uri_option_is_" + kind + r"\(const char \*key\)\n\{(.*?)^\}",
                         source, re.MULTILINE | re.DOTALL)
        if body is None:
            raise ValueError("missing URI predicate for " + kind)
        keys = re.findall(r"!strcasecmp\(key, (MONGOC_URI_\w+)\)", body[1])
        if (len(keys) != body[1].count("strcasecmp") or len(set(keys)) != len(keys)
                or body[1].count("mongoc_uri_option_is_") != int(kind == "int32")):
            raise ValueError("review the URI classification for " + kind)
        if kind == "int32":
            if "return mongoc_uri_option_is_int64(key) ||" not in body[1]:
                raise ValueError("review the narrow URI accessor")
            keys.extend(k for k, v in options.items() if "int64" in v["types"])
        for key in keys:
            options[key]["types"].append(kind)
    yield from options.values()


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


def srv_hosts(root):
    """Retain the ordered SRV host assertion tables from the C release."""
    import ast

    path = "src/libmongoc/tests/test-mongoc-uri.c"
    source = (root / path).read_text()
    start = source.index("test_mongoc_uri_srv(void)")
    end = source.index("test_mongoc_uri_copy_srv_allowed_hosts_suffix(void)")
    uri = None
    for line, raw in enumerate(source[start:end].splitlines(), 1 + source.count("\n", 0, start)):
        opening = re.match(r'uri = mongoc_uri_new(?:_with_error)?\(("[^"]+")', raw.strip())
        if opening:
            uri = ast.literal_eval("b" + opening[1]).decode("utf-8")
            first = line
        elif "mongoc_uri_destroy(uri)" in raw:
            uri = None
        elif re.match(r"(?:VALID|INVALID)", raw.strip()):
            match = re.fullmatch(r'(VALID|INVALID(?:_LEVELS|_NAME|_SUFFIX)?)\(uri, "([^"]+)"\);(?: //.*)?', raw.strip())
            if not match or not uri:
                raise ValueError(f"review SRV test at {line}")
            yield {"source": path, "first": first, "line": line, "uri": uri,
                   "target": match[2], "assertion": match[1]}


def typed_diagnostics(root):
    """Read literal C fixture arrays, preserving escape and position semantics."""
    import ast

    source = (root / RUNNER).read_text()
    literal = r'("(?:[^"\\]|\\.)*")'
    for kind, scope, name, count, keys in (
            ("typed", "typed_values", "cases", 13, ("uri", "fragment", "exclude")),
            ("integer", "typed_values", "warnings", 2, ("uri", "fragment")),
            ("position", "positions", "cases", 8, ("uri", "fragment"))):
        begin = source.index("test_diagnostic_" + scope + "(void)")
        first = source.index("} " + name + "[] = {", begin)
        start = source.index("\n", first) + 1
        end = source.index("};", start)
        pattern = r"\{" + r",\s*".join([literal] * len(keys)) + r"\},"
        table = source[start:end]
        matches = list(re.finditer(pattern, table))
        if len(matches) != count or re.sub(pattern, "", table).strip():
            raise ValueError(f"review typed URI test {kind}")
        for index, match in enumerate(matches):
            values = [ast.literal_eval("b" + raw).decode("utf-8") for raw in match.groups()]
            yield {"kind": kind, "index": index, "source": RUNNER,
                   "first": 1 + source.count("\n", 0, start + match.start()),
                   "last": 1 + source.count("\n", 0, start + match.end()), **dict(zip(keys, values, strict=True))}


def disclosure(root):
    """The C disclosure suite has no published accept/reject column."""
    file = "src/libmongoc/tests/json/credential_disclosure/credential-disclosure.json"
    source = (root / file).read_text()
    corpus = json.loads(source)
    runner = (root / RUNNER).read_text()
    if set(corpus) != {"tests"} or len(corpus["tests"]) != 102:
        raise ValueError("review disclosure fixture count")
    sentinels = re.findall(r'check_uri_disclosure\(uri_string, "([^"]+)"\);', runner)
    if len(sentinels) != 2 or sentinels[1] != "".join(f"%{b:02X}" for b in sentinels[0].encode()):
        raise ValueError("review disclosure literal and encoded markers")
    offset = source.index("[") + 1
    for i, entry in enumerate(corpus["tests"]):
        start = source.index("{", offset)
        decoded, offset = json.JSONDecoder().raw_decode(source, start)
        if (entry != decoded or set(entry) != {"uri", "description"}
                or not any(s.lower() in entry["uri"].lower() for s in sentinels)):
            raise ValueError(f"review disclosure fixture {i}")
        yield {"kind": "sentinel", "index": i, "uri": entry["uri"], "exclude": sentinels,
               "source": file, "first": 1 + source.count("\n", 0, start), "last": 1 + source.count("\n", 0, offset)}

    # Keep repeated inputs with different exclusions as distinct tests.
    for kind, begin, end, pattern, total in (
            ("input", "test_diagnostic_input_disclosure(void)", "test_diagnostic_typed_values(void)",
             r'\{"([^"]+)",\s*"([^"]+)"\}', 16),
            ("argument", "test_diagnostic_typed_values(void)", "test_diagnostic_positions(void)",
             r'check_uri_disclosure\(\s*"([^"]+)",\s*"([^"]+)"\);', 6)):
        a, b = runner.index(begin), runner.index(end)
        found = list(re.finditer(pattern, runner[a:b]))
        if len(found) != total:
            raise ValueError(f"review {kind} diagnostic exclusions")
        for i, match in enumerate(found):
            uri, exclude = match.groups()
            if exclude not in uri or "\\" in uri:
                raise ValueError("nonliteral diagnostic input")
            yield {"kind": kind, "index": i, "uri": uri, "exclude": [exclude], "source": RUNNER,
                   "first": 1 + runner.count("\n", 0, a + match.start()),
                   "last": 1 + runner.count("\n", 0, a + match.end())}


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
