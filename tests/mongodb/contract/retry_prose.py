"""Map the pinned retry prose leaves and C registrations to exact programs."""

import re

READS = "reads"
WRITES = "writes"
PROSE = {kind: f"drivers/retryable-{kind}/tests/README.md" for kind in (READS, WRITES)}
TEST = {kind: f"src/libmongoc/tests/test-mongoc-retryable-{kind}.c" for kind in PROSE}
ENGINE = (WRITES, "1")
REMOVAL = "manual/reference/configuration-options.txt"
LEGACY = {"prerequisite": REMOVAL + "#L4160-L4166", "suite": "write-errors",
          "cases": {"retry_storage_" + suffix: "client.retry_storage" + ("" if i < 2 else "_control")
                    for i, suffix in enumerate(("engine", "prefix", "code", "offset", "case"))}}
PARENTS = {READS: {"2", "3"}, WRITES: {"6"}}

FUNCTIONS = {
    (READS, "2.1"): ["test_retry_reads_sharded_on_other_mongos"],
    (READS, "2.2"): ["test_retry_reads_sharded_on_same_mongos"],
    **{(READS, n): ["test_retryable_reads_prose_" + n.replace(".", "_")] for n in ("3.1", "3.2", "3.3", "4", "5")},
    ENGINE: ["test_unsupported_storage_engine_error"],
    (WRITES, "3"): ["retryable_writes_prose_test_3", "retryable_writes_original_error_find_modify",
                    "retryable_writes_original_error_general_command", "retryable_writes_original_error_bulkwrite"],
    (WRITES, "4"): ["retryable_writes_sharded_on_other_mongos_insert", "retryable_writes_sharded_on_other_mongos_bulkWrite"],
    (WRITES, "5"): ["retryable_writes_sharded_on_same_mongos"],
    **{(WRITES, f"6.{i}"): [f"retryable_writes_prose_test_6_case_{i}"] for i in range(1, 6)},
}


def links():
    def link(suite, history, rule, profile="test-replica"):
        return {"suite": "retry-" + suite, "profile": profile, "history": history, "rule": "client." + rule}

    def native(suite, history, rule, profile="test-replica"):
        return link(suite, "native-driver-retry_" + history, "fault_" + rule, profile)

    def pool(api, action):
        return [native("pool", "wait_" + api, "retry_pool_" + action),
                link("cmap", "helper-retry-pool-" + api, "helper_retry_pool_" + action)]

    def router(*names, read=False):
        return [native("routers", ("find_" if read else "") + "router_" + name,
                       ("read_" if read else "retry_") + "router_" + name, "test-routers") for name in names]

    def members(*names):
        return [native("members", "member_" + name, "retry_member_" + name, "voters") for name in names]

    def errors(*names):
        return [native("sequences", "sequence_" + name, "retry_" + name) for name in names]

    return {
        (READS, "1"): pool("find", "read"),
        (READS, "2.1"): router("other", read=True),
        (READS, "2.2"): router("same", read=True),
        (READS, "3.1"): members("other"),
        (READS, "3.2"): members("ordinary", "enabled"),
        (READS, "3.3"): members("default"),
        (READS, "4"): errors("read_limit"),
        (READS, "5"): errors("read_limit"),
        ENGINE: [],
        (WRITES, "2"): pool("insert", "write"),
        (WRITES, "3"): [*errors("original", "message"), native("sequences", "concern_modify", "retry_modify"),
                        native("sequences", "concern_general", "retry_general"),
                        native("sequences", "concern_bulk", "retry_bulk_concern")],
        (WRITES, "4"): router("other", "bulk"),
        (WRITES, "5"): router("same", "labelled"),
        (WRITES, "6.1"): errors("latest"),
        (WRITES, "6.2"): errors("first"),
        (WRITES, "6.3"): errors("mixed"),
        (WRITES, "6.4"): errors("write_limit"),
        (WRITES, "6.5"): errors("write_limit"),
    }


def sections(text, kind):
    lines = text.splitlines()
    start = lines.index("## Prose Tests")
    end = next(i for i in range(start + 1, len(lines)) if lines[i].startswith("## "))
    headings = []
    parent = None
    for i in range(start + 1, end):
        line = lines[i]
        if not line.startswith("###"):
            continue
        if m := re.match(r"^### (\d+)[.:] ", line):
            number = parent = m[1]
        elif kind == READS and (m := re.match(r"^#### (\d+)\.(\d+) ", line)) and m[1] == parent:
            number = parent + "." + m[2]
        elif kind == WRITES and parent == "6" and (m := re.match(r"^#### Case (\d+): ", line)):
            number = "6." + m[1]
        else:
            raise ValueError(f"unrecognized retry heading {line}")
        headings.append((number, i + 1))
    expected = []
    for k, n in links():
        if k == kind:
            if n.endswith(".1"):
                expected.append(n.split(".")[0])
            expected.append(n)
    if [n for n, _ in headings] != expected:
        raise ValueError(f"review numbered retryable {kind} tests")
    for (n, first), (_, stop) in zip(headings, [*headings[1:], ("", end + 1)], strict=True):
        if n in PARENTS[kind]:
            continue
        if ("MMAPv1" in lines[first - 1]) != ((kind, n) == ENGINE):
            raise ValueError("review legacy storage engine condition")
        yield n, f"{PROSE[kind]}#L{first}-L{stop-1}"


def registrations(source, kind):
    suite = rf"/retryable_{kind}/(?:prose_test_|sharded/|unsupported_storage_engine_error)"
    marked = re.findall(rf'"{suite}[^"]*"', source)
    matches = list(re.finditer(rf'TestSuite_Add(?:Full|MockServerTest)\(\s*suite,\s*"{suite}[^"]*",\s*(\w+),', source))
    ordered = [f for (k, _), names in FUNCTIONS.items() if k == kind for f in names]
    if len(marked) != len(matches) or [m[1] for m in matches] != ordered:
        raise ValueError(f"unexpected C retryable {kind} tests")
    items = {}
    for m in matches:
        name = m[1]
        found = list(re.finditer(rf"^{name}\(void(?: \*\w+)?\)$", source, re.M))
        if len(found) != 1:
            raise ValueError(f"missing unique definition of {name}")
        prefix = f"libmongoc/{TEST[kind]}#L"
        items[name] = {"name": name, "function": prefix + str(1 + source.count("\n", 0, found[0].start())),
                       "registration": prefix + str(1 + source.count("\n", 0, m.start()))}
    return items


def extract(docs, root):
    if "removed the deprecated MMAPv1 storage engine" not in " ".join(docs[REMOVAL].splitlines()[4159:4166]):
        raise ValueError("review the storage engine prerequisite")
    rows = []
    for kind in PROSE:
        tests = registrations((root / TEST[kind]).read_text(), kind)
        for n, section in sections(docs[PROSE[kind]], kind):
            key = kind, n
            rows.append({"kind": kind, "number": n, "section": section,
                         "requiresMMAPv1": key == ENGINE, "links": links()[key],
                         **({"private": LEGACY} if key == ENGINE else {}),
                         "cTests": [tests[f] for f in FUNCTIONS.get(key, ())]})
    return rows


def validate(rows, suites, rules):
    from mongo80 import retry_errors

    expected = links()
    if [(r["kind"], r["number"]) for r in rows] != list(expected):
        raise ValueError("incomplete retryable prose inventory")
    plans = {k: {p.name: p for p in group} for k, group in suites.items()}
    seen = {k: set() for k in plans}
    for row in rows:
        key = kind, n = row["kind"], row["number"]
        if (row["requiresMMAPv1"] is not (key == ENGINE) or row["links"] != expected[key]
                or [f["name"] for f in row["cTests"]] != FUNCTIONS.get(key, [])):
            raise ValueError(f"invalid retryable {kind} mapping {n}")
        for test in row["cTests"]:
            for label in ("function", "registration"):
                if not re.fullmatch(rf"libmongoc/{re.escape(TEST[kind])}#L[1-9]\d*", test[label]):
                    raise ValueError(f"invalid retryable {kind} C reference {n}")
        pattern = re.escape(PROSE[kind]) + r"#L(\d+)-L(\d+)"
        section = re.fullmatch(pattern, row["section"])
        if not section:
            raise ValueError(f"invalid retryable {kind} section {n}")
        first, last = map(int, section.groups())
        if key == ENGINE:
            private = row.get("private")
            actual = {case.name: case.rules[0] for case in retry_errors.STORAGE}
            if (private != LEGACY or actual != LEGACY["cases"] or len(actual) != len(retry_errors.STORAGE)
                    or not set(retry_errors.STORAGE).issubset(retry_errors.CASES)):
                raise ValueError("missing private storage error program")
            for rule in set(actual.values()):
                entry = rules[rule]
                if (entry.get("witness") != "driver-model" or private["prerequisite"] not in entry["evidence"]
                        or not any(first <= int(m[1]) <= int(m[2]) <= last for ref in entry["evidence"]
                                   if (m := re.fullmatch(pattern, ref)))):
                    raise ValueError("missing private storage error citation")
        elif "private" in row:
            raise ValueError("unexpected private retry error program")
        for link in row["links"]:
            suite, name, rule = link["suite"], link["history"], link["rule"]
            p = plans[suite].get(name)
            if (p is None or p.profile != link["profile"] or rule not in rules
                    or not any(rule in s.rules for s in p.steps)):
                raise ValueError(f"missing retryable {kind} test {n} site {name}")
            if not any(first <= int(m[1]) <= int(m[2]) <= last for ref in rules[rule]["evidence"]
                       if (m := re.fullmatch(pattern, ref))):
                raise ValueError(f"missing retryable {kind} citation {n} for {rule}")
            seen[suite].add(name)
    for suite, by_name in plans.items():
        if len(by_name) != len(suites[suite]) or seen[suite] != set(by_name):
            raise ValueError(f"duplicate or unmapped program in {suite}")
    return suites
