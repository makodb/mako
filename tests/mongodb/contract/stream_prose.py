"""Trace the change stream prose tests to their replica and router scenarios."""

import re

PROSE = "drivers/change-streams/tests/README.md"
TEST = "src/libmongoc/tests/test-mongoc-change-stream.c"
REMOVED = {5, 9, 10, 12, 15, 16}
NUMBERED = {11, 13, 14, 17, 18}

# Associate descriptive C names only after checking the source of the
# function. A source association does not imply that test ran here.
FUNCTIONS = {
    1: "test_change_stream_live_track_resume_token",
    2: "test_change_stream_live_missing_resume_token",
    3: "test_change_stream_resumable_error",
    4: "test_change_stream_resumable_error",
    6: "test_change_stream_live_read_prefs",
    7: "test_change_stream_batchSize0",
    8: "test_change_stream_resumable_error",
    **{n: f"prose_test_{n}" for n in NUMBERED},
}


def links():
    def witness(rule, *names, profile="replica", suite="all"):
        return [{"suite": suite, "profile": profile, "history": "driver-stream_" + name,
                 "rule": "client." + rule} for name in names]

    def both(rule, *names, router=None):
        return [*witness(rule, *names),
                *witness(router or rule, *("routed_" + name for name in names), profile="router")]

    def control(rule, *names):
        rows = []
        for prefix, suite, profile, extra in (("native-", "server-faults", "test-replica", ""),
                                             ("router-native-", "router-faults", "test-routers", "router_")):
            for name in names:
                rows.append({"suite": suite, "profile": profile, "history": prefix + "driver-stream_recovery_" + name,
                             "rule": "client.fault_stream_" + extra + rule})
        return rows

    pages = ("position_full", "position_filtered")
    expired = ("expired_before", "expired_after")
    return {
        1: both("stream_position", *pages),
        2: [*witness("watch_token_error", "published_base_11"),
            *witness("stream_routed_fatal", "routed_token_removed", profile="router")],
        3: [*both("expired_start", expired[0]), *both("expired_resume", expired[1])],
        4: [*control("open", "open"), *control("stop", "stop")],
        5: [],
        6: [*witness("stream_member_resume", "member_primary", "member_secondary", profile="voters"),
            {"suite": "router-faults", "profile": "test-routers",
             "history": "router-native-driver-stream_recovery_cleanup", "rule": "client.fault_stream_router_pref"}],
        7: both("stream_page", *pages, router="stream_routed_page"),
        8: control("cleanup", "cleanup"),
        9: [],
        10: [],
        11: [*both("stream_page_end", *pages), *both("stream_token", *pages),
             *witness("stream_routed_wait", "routed_position_full", "routed_position_filtered", profile="router")],
        12: [],
        13: both("stream_position", *pages),
        14: witness("stream_initial_token", "initial_startAtOperationTime", "initial_startAfter", "initial_resumeAfter"),
        15: [],
        16: [],
        17: both("expired_start", expired[0]),
        18: both("expired_resume", expired[1]),
        19: both("split", "split", router="stream_routed_split"),
    }


def registration(source, name):
    def unique(pattern):
        matches = list(re.finditer(pattern, source, re.M))
        if len(matches) != 1:
            raise ValueError(f"expected one C function and registration for {name}")
        line = source.count("\n", 0, matches[0].start()) + 1
        return f"libmongoc/{TEST}#L{line}"

    definition = unique(rf"^{name}\(void(?: \*\w+)?\)$")
    site = unique(rf'TestSuite_Add(?:Full|MockServerTest)\(suite,\s*"/change_streams?/[^"]+",\s*{name}\b')
    return {"name": name, "function": definition, "registration": site}


def extract(text, source):
    header = "## Prose Tests\n"
    if text.count(header) != 1:
        raise ValueError("missing change stream prose section")
    offset = text.index(header)
    lines = text.splitlines()
    cases = links()
    starts = [(int(m[1]), text.count("\n", 0, m.start()) + 1)
              for m in re.compile(r"^(\d+)\. ", re.M).finditer(text, offset)]
    ids = re.findall(r'^prose_test_(\d+)\(', source, re.M)
    paths = re.findall(r'"/change_streams?/[^"]*?prose_test_(\d+)\b', source)
    numbers = sorted(NUMBERED)
    if ([n for n, _ in starts] != list(cases) or sorted(map(int, ids)) != numbers
            or sorted(map(int, paths)) != numbers):
        raise ValueError("review change stream prose tests and C registrations")
    rows = []
    for (n, start), (_, next_start) in zip(starts, [*starts[1:], (0, len(lines)+1)], strict=True):
        removed = lines[start-1] == f"{n}. **Removed**"
        omitted = "cannot be run against sharded topologies" in " ".join(lines[start-1:next_start-1])
        if removed != (n in REMOVED) or omitted != (n == 14):
            raise ValueError(f"review change stream test applicability {n}")
        profiles = [] if removed else ["replica"] if omitted else ["replica", "router"]
        row = {"number": n, "section": f"{PROSE}#L{start}-L{next_start-1}", "removed": removed,
               "topologies": profiles, "links": cases[n]}
        if n in FUNCTIONS:
            row["cTest"] = registration(source, FUNCTIONS[n])
        rows.append(row)
    return rows


def validate(rows, clients, native, routers, rules):
    cases = links()
    if [r["number"] for r in rows] != list(cases):
        raise ValueError("missing or repeated change stream prose test")
    pools = {key: {p.name: p for p in group} for key, group in
             (("all", clients), ("server-faults", native), ("router-faults", routers))}
    selected = {key: set() for key in pools}
    for row in rows:
        n = row["number"]
        topologies = [] if n in REMOVED else ["replica"] if n == 14 else ["replica", "router"]
        registration = row.get("cTest", {})
        if (row["links"] != cases[n] or row["removed"] is not (n in REMOVED)
                or row["topologies"] != topologies or registration.get("name") != FUNCTIONS.get(n)
                or ("cTest" in row) != (n in FUNCTIONS)):
            raise ValueError(f"invalid change stream prose mapping {n}")
        for key in ("function", "registration"):
            if n in FUNCTIONS and not re.fullmatch(rf"libmongoc/{re.escape(TEST)}#L[1-9]\d*", registration[key]):
                raise ValueError(f"invalid C reference for change stream test {n}")
        section = re.fullmatch(re.escape(PROSE) + r"#L(\d+)-L(\d+)", row["section"])
        if not section:
            raise ValueError(f"invalid change stream prose section {n}")
        first, last = map(int, section.groups())
        covered = set()
        for link in row["links"]:
            suite, name, key = link["suite"], link["history"], link["rule"]
            plan = pools[suite].get(name)
            if (plan is None or plan.profile != link["profile"] or key not in rules
                    or not any(key in step.rules for step in plan.steps)):
                raise ValueError(f"missing change stream test {n} rule site in {name}")
            if not any(first <= int(m[1]) <= int(m[2]) <= last for ref in rules[key]["evidence"]
                       if (m := re.fullmatch(re.escape(PROSE) + r"#L(\d+)-L(\d+)", ref))):
                raise ValueError(f"missing change stream prose citation {n} in {key}")
            covered.add("router" if plan.profile in ("router", "test-routers") else "replica")
            selected[suite].add(name)
        if covered != set(topologies):
            raise ValueError(f"incomplete topology links for change stream test {n}")
    return tuple([p for name, p in pool.items() if name in selected[key]] for key, pool in pools.items())
