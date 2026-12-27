"""Trace every numbered CRUD prose test through the public source and the C API."""

import re

PROSE = "drivers/crud/tests/README.md"
TEST = "src/libmongoc/tests/test-mongoc-crud.c"
NATIVE = "server-faults"


# These are reviewed links, never inferred from a MongoDB result. Listing a
# scenario identifies where we check it. Its verdict comes from the report.
def links():
    def witness(rule, *names, native=False):
        prefix = "native-driver-" if native else "driver-"
        return [{"suite": NATIVE if native else "all", "history": prefix + name, "rule": "client." + rule}
                for name in names]

    concerns = witness("fault_bulk_concerns", "prose_bulk_21", native=True)
    return {
        1: witness("fault_insert_info", "insert_concern_info", native=True),
        2: witness("validation_info", "insert_validation_info"),
        3: witness("bulk_count", "bulk-count-100001"),
        4: witness("bulk_payload", "bulk-payload-ack"),
        5: concerns,
        6: witness("bulk_duplicates", "bulk-duplicate-0", "bulk-duplicate-1"),
        7: witness("bulk_pages", "bulk_pages"),
        8: witness("bulk_pages_session", "txn_bulk_pages_commit", "txn_bulk_pages_abort"),
        9: witness("fault_bulk_pages", "prose_bulk_9_1", native=True),
        10: witness("bulk_silent_limit", "bulk-silent-generated-original", "bulk-silent-replace-original"),
        11: witness("bulk_namespace", "bulk-namespace-same", "bulk-namespace-new"),
        12: witness("bulk_no_room", "bulk-oversize-document", "bulk-oversize-namespace"),
        13: [],
        14: witness("explain_time", "timed_explain"),
        15: witness("bulk_no_reply", "bulk-payload-unack"),
        16: witness("id_first", "generated_one", "generated_client", "cb_generated_plain", "cb_generated_opts"),
        17: witness("name_dot", "namespace_write_dots"),
        18: witness("fault_bulk_later", "prose_bulk_18", native=True),
        19: [*witness("bulk_eager_append", "handles_invalid_suffix"),
             *witness("bulk_late_size", "bulk-oversize-late-document", "bulk-oversize-late-namespace")],
        20: witness("fault_bulk_duplicates", "prose_bulk_20", native=True),
        21: concerns,
        22: witness("fault_bulk_stop", "prose_bulk_22_0", "prose_bulk_22_1", native=True),
        23: witness("fault_bulk_pages", "prose_bulk_23_0", "prose_bulk_23_1", native=True),
    }


# An exact API limitation or removal must survive even when a related
# predicate passes. Cases 5 and 21 deliberately share a two-batch history.
DISPOSITION = {10: "release-only", 13: "removed", 14: "generic-command",
               17: "partial", 19: "related-only"}
REGISTERED = {*range(1, 13), 15, 17}


def _sites(pattern, text):
    sites = {}
    for match in re.finditer(pattern, text, re.M):
        number = int(match[1])
        if number in sites:
            raise ValueError(f"repeated CRUD prose test {number}")
        sites[number] = text.count("\n", 0, match.start()) + 1
    return sites


def extract(text, c_tests):
    """Read live registrations as well as function definitions in the pinned C release."""
    cases = links()
    starts = _sites(r"^### (\d+)\. ", text)
    functions = _sites(r"^prose_test_(\d+)\(void(?: \*ctx)?\)$", c_tests)
    registered = _sites(r'"/crud/prose_test_(\d+) [^"]*",\s*prose_test_\1\b', c_tests)
    if list(starts) != list(cases) or functions.keys() != REGISTERED or registered.keys() != REGISTERED:
        raise ValueError("review the numbered CRUD prose tests and C registrations")
    lines = text.splitlines()
    rows = []
    for number, start in starts.items():
        end = starts.get(number + 1, len(lines) + 1) - 1
        heading, *body = lines[start - 1:end]
        removed = heading.endswith("*Removed*") or "Removed." in body
        if removed != (number in (10, 13)):
            raise ValueError(f"review CRUD prose removal {number}")
        row = {"number": number, "section": f"{PROSE}#L{start}-L{end}", "removed": removed,
               "disposition": DISPOSITION.get(number, "scenario"), "links": cases[number]}
        if number in functions:
            row.update(function=f"libmongoc/{TEST}#L{functions[number]}",
                       registration=f"libmongoc/{TEST}#L{registered[number]}")
        rows.append(row)
    return rows


def validate(rows, clients, native, rules):
    """Require executable rule sites with citations inside each distinct section."""
    cases = links()
    if [r["number"] for r in rows] != list(cases):
        raise ValueError("missing or repeated CRUD prose section")
    pools = {"all": {h.name: h for h in clients}, NATIVE: {h.name: h for h in native}}
    selected = {name: set() for name in pools}
    for row in rows:
        number = row["number"]
        if (row["links"] != cases[number] or row["disposition"] != DISPOSITION.get(number, "scenario")
                or row["removed"] is not (number in (10, 13))
                or any((field in row) != (number in REGISTERED) for field in ("function", "registration"))):
            raise ValueError(f"invalid CRUD prose mapping {number}")
        section = re.fullmatch(re.escape(PROSE) + r"#L(\d+)-L(\d+)", row["section"])
        if not section:
            raise ValueError(f"invalid CRUD prose section {number}")
        first, last = map(int, section.groups())
        for link in row["links"]:
            group, name, rule = link["suite"], link["history"], link["rule"]
            plan = pools[group].get(name)
            if plan is None or rule not in rules or not any(rule in step.rules for step in plan.steps):
                raise ValueError(f"missing CRUD prose rule site {number} in {name}")
            if not any(first <= int(site[1]) <= int(site[2]) <= last for ref in rules[rule]["evidence"]
                       if (site := re.fullmatch(re.escape(PROSE) + r"#L(\d+)-L(\d+)", ref))):
                raise ValueError(f"missing CRUD prose citation {number} in {rule}")
            selected[group].add(name)
    # Preserve scheduler order and run shared tests only once.
    return tuple([p for name, p in pool.items() if name in selected[key]] for key, pool in pools.items())
