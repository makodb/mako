"""Numbered backpressure prose and C release tests with separate timing and version gates."""

import re

PROSE = "drivers/client-backpressure/tests/README.md"
C = "src/libmongoc/tests/test-client-backpressure.c"
FUNCTIONS = {i: [f"test_backpressure_prose_{i}"] for i in (1, 3, 4, 5)}
FUNCTIONS[4].append("test_backpressure_max_adaptive_retries_0")
SCENARIOS = {
    1: ("paired timing", {"insert": "insert"}),
    2: ("removed", {}),
    3: ("command events", {"find_default": "default"}),
    4: ("command events", {"find_one": "one", "find_zero": "zero"}),
    5: ("MongoDB 9.0+", {}),
}


def mappings(n):
    return [{"history": "native-driver-adaptive_" + key, "rule": "client.fault_adaptive_" + rule}
            for key, rule in SCENARIOS[n][1].items()]


def extract(docs, root):
    text = docs[PROSE]
    source = (root / C).read_text()
    sections = [(int(m[1]), text.count("\n", 0, m.start()) + 1)
                for m in re.finditer(r"^#### Test (\d+): ", text, re.M)]
    if [n for n, _ in sections] != list(SCENARIOS) or set(re.findall(
            r'^test_backpressure_prose_(\d+)\(', source, re.M)) != {"1", "3", "4", "5"}:
        raise ValueError("review numbered backpressure tests")
    lines = text.splitlines()
    rows = []
    for (n, first), (_, stop) in zip(sections, [*sections[1:], (None, len(lines) + 1)], strict=True):
        body = " ".join(lines[first - 1:stop - 1])
        if (("REMOVED" in body) != (n == 2) or ("MongoDB 9.0+" in body) != (n == 5)
                or ("MongoDB 4.4+" in body) != (n in (1, 3, 4))):
            raise ValueError(f"review backpressure test prerequisites {n}")
        functions = []
        for name in FUNCTIONS.get(n, []):
            item = {"name": name}
            for key, pattern in (("definition", rf"^{name}\(void \*\w+\)"),
                                 ("registration", rf'TestSuite_AddFull\(suite,\s*"/backpressure/[^"]+",\s*{name},')):
                match, = re.finditer(pattern, source, re.M)
                line = 1 + source.count("\n", 0, match.start())
                item[key] = f"libmongoc/{C}#L{line}"
            functions.append(item)
        rows.append({"number": n, "section": f"{PROSE}#L{first}-L{stop-1}", "scope": SCENARIOS[n][0],
                     "cTests": functions, "links": mappings(n)})
    return rows


def validate(rows, group, rules):
    if [r["number"] for r in rows] != list(SCENARIOS):
        raise ValueError("missing backpressure test")
    programs = {p.name: p for p in group}
    for row in rows:
        n = row["number"]
        if (row["scope"] != SCENARIOS[n][0] or row["links"] != mappings(n)
                or [r["name"] for r in row["cTests"]] != FUNCTIONS.get(n, [])):
            raise ValueError(f"incorrect backpressure mapping {n}")
        pattern = re.escape(PROSE) + r"#L(\d+)-L(\d+)"
        section = re.fullmatch(pattern, row["section"])
        if not section:
            raise ValueError(f"invalid backpressure reference {n}")
        first, last = map(int, section.groups())
        for link in row["links"]:
            plan = programs.pop(link["history"], None)
            key = link["rule"]
            if (plan is None or plan.index != n or plan.profile != "test-replica"
                    or not any(key in s.rules for s in plan.steps)):
                raise ValueError(f"missing backpressure scenario {n}")
            if not any(first <= int(m[1]) <= int(m[2]) <= last for ref in rules[key]["evidence"]
                       if (m := re.fullmatch(pattern, ref))):
                raise ValueError(f"missing backpressure citation {n}")
    if programs or len({p.name for p in group}) != len(group):
        raise ValueError("unmapped or repeated backpressure program")
    return group
