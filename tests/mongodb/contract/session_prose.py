"""Bind the session prose sections to independently enumerated client histories."""

import re


PROSE = "drivers/sessions/tests/README.md"
TEST = "src/libmongoc/tests/test-mongoc-client-session.c"
HEADER = "src/libmongoc/src/mongoc/mongoc-client-session.h"
SKIPPED = {
    7: "The client API accepts one authenticated user per connection.",
    15: "Removed upstream.",
    16: "No public client API to add a user to an established connection.",
    17: "No public client API to change users on an established connection.",
    23: "The live session exposes a getter only. The setter is on session options.",
}
NOTES = {
    2: "Keep the literal unused schedule and a used-session control.",
    4: "Include the C helper registrations and additional public wrappers.",
    5: "Pass a saved sessionId to the foreign client. The two pointer setters require a live same-client handle.",
    6: "Reuse a copied option only. A pointer is no longer valid after destruction.",
    10: "Check the two used UUIDs on primary client teardown in each paired method history.",
    14: "Five trials of eight concurrent C workers with one pooled client.",
    18: "A private relay omits or nulls the timeout on a real replica member's hello responses.",
    19: "Keep startup failure distinct from failure on the two dependent operations.",
}
SETTERS = ("bulk_set_client", "bulk_set_session")
NUMBERED = {1, 3, 21, 22}


def registrations():
    """One anchor per named helper in the public C test source."""
    table = {name: "session_method_" + name for name in (
        "aggregate", "insert_one", "insert_many", "replace_one", "update_one", "update_many",
        "delete_one", "delete_many")}
    for key in ("raw_read", "raw_write", "read", "write", "read_write"):
        table[key + "_cmd"] = "session_command_client_" + key
    table.update({
        "db_cmd": "session_command_database_raw_read",
        "cursor": "session_method_find_with_opts",
        "drop": "session_namespace_collection_drop_with_opts",
        "drop_index": "session_catalog_collection_drop_index_with_opts",
        "create_index": "session_catalog_collection_create_indexes_with_opts",
        "rename": "session_namespace_collection_rename_with_opts",
        "fam": "session_atomic_findOneAndUpdate",
        "db_drop": "session_namespace_database_drop_with_opts",
        "gridfs_find": "session_gridfs_find_with_opts",
        "gridfs_find_one": "session_gridfs_find_one_with_opts",
        "watch": "stream_session_watch_collection",
        "create": "session_namespace_database_create_collection",
        "database_names": "session_catalog_client_get_database_names_with_opts",
        "find_databases": "session_catalog_client_find_databases_with_opts",
        "find_collections": "session_catalog_database_find_collections_with_opts",
        "collection_names": "session_catalog_database_get_collection_names_with_opts",
        "bulk": "cb_session_bulk_constructor",
        "find_indexes": "session_catalog_collection_find_indexes_with_opts",
        **{name: "cb_session_" + name for name in SETTERS},
    })
    return table


def method_pairs():
    names = set(registrations().values())
    names.update(f"session_command_{scope}_{key}" for scope in ("database", "collection")
                 for key in ("raw_read", "raw_write", "read", "write", "read_write"))
    names.update(("stream_session_watch_database", "stream_session_watch_client",
                  "session_atomic_findOneAndReplace", "session_atomic_findOneAndDelete",
                  "session_method_count_documents"))
    tags = {"session_" + key: "session_" + key + "_pair"
            for key in ("method", "command", "atomic", "catalog", "namespace")}
    tags.update({"cb_session_bulk": "session_bulk_pair", "stream_session_watch": "session_watch_pair",
                 "session_gridfs": "grid_lookup_session"})
    return {name: next(rule for key, rule in tags.items() if name.startswith(key + "_"))
            for name in sorted(names)}


def links():
    def site(name, rule, profile="replica"):
        return {"history": "driver-" + name, "profile": profile, "rule": "client." + rule}

    def rejected(name, rule):
        if name.startswith("stream_session_watch_"):
            rule = "session_watch_invalid"
        if name == "cb_session_bulk_constructor":
            rule = "session_bulk_invalid"
        return site(name, rule)

    table = {n: [] for n in range(1, 24)}
    for n in (1, 21, 22):
        table[n] = [site(f"session_prose_{n}", f"session_prose_{n}")]
    for kind in ("direct", "pool"):
        for state in ("unused", "used"):
            table[2].append(site(f"session_order_{state}_{kind}", "session_pool_" + state))
        table[20].append(site("session_heartbeat_" + kind, "session_heartbeat"))
    for profile in ("replica", "router"):
        for operation in ("ping", "aggregate", "find", "insert"):
            table[3].append(site(f"gossip_{profile}_{operation}", "session_gossip", profile))
    for name, rule in method_pairs().items():
        table[4].append(site(name, rule))
        if not name.startswith("cb_session_bulk_set_"):
            table[5].append(rejected(name, "session_method_foreign"))
            table[6].append(rejected(name, "session_method_expired"))
        table[10].append(site(name, "session_method_returned"))
    for n, stage in ((8, "first"), (9, "more")):
        table[n] = [site("window_implicit_" + stage, "session_buffer_" + stage)]
    for kind in ("standalone", "replica", "voters", "mongos", "balanced"):
        routed = kind in ("mongos", "balanced")
        for mode in ("primary", "primaryPreferred", "secondary", "secondaryPreferred", "nearest"):
            table[11].append(site(f"window_session_mode_{kind}_{mode}",
                                  "session_read_router" if routed else "session_read_prefs",
                                  "voters" if routed else kind))
    for n, state in ((12, "returned"), (13, "checked")):
        table[n] = [site(f"fork_session_{state}_{used}", "session_fork_" + state)
                    for used in ("unused", "used")]
    table[14] = [site("session_checkout", "session_checkout")]
    for mode in ("absent", "null"):
        table[18].append(site("session_support_" + mode, "session_support_implicit"))
        table[19].append(site("session_support_" + mode, "session_support_start"))
    return table


def locate(source, pattern, path=TEST):
    hits = list(re.finditer(pattern, source, re.M))
    if len(hits) != 1:
        raise ValueError(f"expected one C session source location for {pattern}")
    line = source.count("\n", 0, hits[0].start()) + 1
    return f"libmongoc/{path}#L{line}"


def c_methods(source):
    entries = re.findall(r'add_session_test(?:_wc)?\(suite, "/Session/(\w+)", test_(\w+), (true|false)', source)
    expected = registrations()
    if (len(entries) != 31 or {key for key, _, _ in entries} != set(expected) - set(SETTERS)
            or any(key != fn for key, fn, _ in entries)):
        raise ValueError("review C session helper registrations")
    flags = {name: rc == "true" for name, _, rc in entries}
    result = []
    for name, history in sorted(expected.items()):
        if name in SETTERS:
            locate(source, rf"\.test_fn = test_{name}\b")
            pattern = rf'"/Session/{name} \[lock:live-server\]",\s*run_session_test_bulk_operation,'
        else:
            pattern = rf'add_session_test(?:_wc)?\(suite, "/Session/{name}", test_{name},'
        result.append({"name": name, "registration": locate(source, pattern),
                       "function": locate(source, rf"^test_{name}\(session_test_t \*test\)$"),
                       "history": "driver-" + history, "allowReadConcern": flags.get(name, True),
                       "wrongClient": name not in SETTERS})
    return result


def extract(text, source, header):
    start = text.index("## Prose tests\n")
    end = text.index("## Changelog\n", start)
    headings = [(int(m[1]), text.count("\n", 0, m.start()) + 1) for m in
                re.compile(r"^### (\d+)\. ", re.M).finditer(text, start, end)]
    cases = links()
    if [n for n, _ in headings] != list(cases):
        raise ValueError("review session prose test numbering")
    numbered = re.findall(r'"/Session/(?:snapshot/)?prose_test_(\d+) ', source)
    if sorted(map(int, numbered)) != sorted(NUMBERED):
        raise ValueError("review numbered C session tests")
    lines = text.splitlines()
    rows = []
    stop = text.count("\n", 0, end) + 1
    for (n, first), (_, after) in zip(headings, [*headings[1:], (0, stop)], strict=True):
        if ("**Removed**" in lines[first-1]) != (n == 15):
            raise ValueError("review removed session prose tests")
        row = {"number": n, "section": f"{PROSE}#L{first}-L{after-1}", "links": cases[n]}
        if n in SKIPPED or n in NOTES:
            row["note"] = SKIPPED.get(n, NOTES.get(n))
        if n == 4:
            row["cMethods"] = c_methods(source)
        if n in NUMBERED:
            name = "test_sessions_prose_3" if n == 3 else f"test_sessions_snapshot_prose_test_{n}"
            row["cTest"] = {"function": locate(source, rf"^{name}\(void \*ctx\)$"),
                            "registration": locate(source, rf'"/Session/(?:snapshot/)?prose_test_{n} [^"]+",\s*{name},')}
        if n == 23:
            if "mongoc_client_session_set_snapshot_time(" in header:
                raise ValueError("review live snapshot time setter")
            row["readOnly"] = [locate(header, r"^mongoc_client_session_get_snapshot_time\(", HEADER),
                               locate(header, r"^mongoc_session_opts_set_snapshot_time\(", HEADER),
                               locate(source, "Prose test 23,")]
        rows.append(row)
    return rows


def validate(rows, clients, rules):
    cases = links()
    if [row["number"] for row in rows] != list(cases):
        raise ValueError("missing session prose tests")
    lookup = {p.name: p for p in clients}
    selected = {"driver-session_support_present"}
    for row in rows:
        n = row["number"]
        if (row["links"] != cases[n] or bool(cases[n]) == (n in SKIPPED)
                or row.get("note") != SKIPPED.get(n, NOTES.get(n))):
            raise ValueError(f"invalid session prose mapping {n}")
        if n == 4:
            mapped = {r["name"]: r["history"] for r in row["cMethods"]}
            if len(row["cMethods"]) != 33 or mapped != {k: "driver-" + v for k, v in registrations().items()}:
                raise ValueError("missing C session method")
        if ("cTest" in row) != (n in NUMBERED) or ("readOnly" in row) != (n == 23):
            raise ValueError("invalid C session source trace")
        match = re.fullmatch(re.escape(PROSE) + r"#L(\d+)-L(\d+)", row["section"])
        if not match:
            raise ValueError("invalid session test section")
        first, last = map(int, match.groups())
        for site in row["links"]:
            name, key = site["history"], site["rule"]
            plan = lookup.get(name)
            if (plan is None or plan.profile != site["profile"] or key not in rules
                    or not any(key in s.rules for s in plan.steps)):
                raise ValueError(f"missing session test {n} rule site in {name}")
            if not any(first <= int(m[2]) and int(m[1]) <= last for ref in rules[key]["evidence"]
                       if (m := re.fullmatch(re.escape(PROSE) + r"#L(\d+)-L(\d+)", ref))):
                raise ValueError(f"missing session prose citation {key}")
            selected.add(name)
    if selected - lookup.keys():
        raise ValueError("missing positive session capability control")
    return [p for p in clients if p.name in selected]
