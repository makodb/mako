"""Audit explicit test plan headings against one reviewed entry point each.

A plan can contain many cases. An example points into the contract, without
claiming completeness, a passing verdict, or transitive citation credit.
"""

from collections import Counter

# Each document in this revision has at most one such heading.
EXAMPLES = {
    "auth/auth.md": (
        "client.scram_negotiate",
        "Explicit and negotiated credentials, failure class, preparation and handshake counters. Iteration checks are separate."),
    "bson-binary-encrypted/binary-encrypted.md": (
        "client.vault_explicit",
        "The plan delegates to client-side encryption."),
    "bson-binary-uuid/uuid.md": (
        "client.uuid_explicit",
        "Explicit and implicit conversions have separate checks."),
    "bson-binary-vector/bson-binary-vector.md": (
        "client.vector_storage",
        "See the vector fixtures and the independent array conversions."),
    "bson-corpus/bson-corpus.md": (
        "client.corpus_canonical",
        "The corpus separates valid input, decode errors and parse errors."),
    "bson-objectid/objectid.md": (
        "client.oid_unsigned",
        "Include the high timestamp bit."),
    "causal-consistency/causal-consistency.md": (
        "client.operation_time",
        "Track clocks independently of causal read concern."),
    "change-streams/change-streams.md": (
        "client.stream_token",
        "Resume tokens are distinct from stored change documents."),
    "client-backpressure/client-backpressure.md": (
        "client.fault_adaptive_insert",
        "The companion plan supplies retry schedules."),
    "client-side-encryption/client-side-encryption.md": (
        "client.range_prose",
        "Range checks use a private key vault. Provider-dependent cases have separate prerequisites."),
    "client-side-operations-timeout/client-side-operations-timeout.md": (
        "client.timeout_insert_batches",
        "Track timeout budgets through batches."),
    "collation/collation.md": (
        "client.collated_drop",
        "Named deletion among equal keys with different collations. The broader method list has separate coverage."),
    "compression/OP_COMPRESSED.md": (
        "client.codec_ping",
        "Check the example URI order against the advertised server set."),
    "connection-monitoring-and-pooling/connection-monitoring-and-pooling.md": (
        "client.pool_subscription",
        "The companion plan includes event subscriptions."),
    "connection-string/connection-string-spec.md": (
        "client.uri_parse",
        "Use parser fixtures before network activity."),
    "crud/bulk-write.md": (
        "client.bulk_profile",
        "The bulk write section points at the CRUD tests."),
    "crud/crud.md": (
        "client.bulk_profile",
        "The same companion file also contains non-bulk cases."),
    "dbref/dbref.md": (
        "client.dbref_basic",
        "Separate decoding and encoding."),
    "enumerate-collections/enumerate-collections.md": (
        "client.list_collections_capped",
        "Check both the filter and the implicit nameOnly setting."),
    "enumerate-databases/enumerate-databases.md": (
        "client.inventory_databases",
        "String and document results use separate methods."),
    "extended-json/extended-json.md": (
        "client.corpus_canonical",
        "The plan points at the corpus. Printed field order has a separate check."),
    "gridfs/gridfs-spec.md": (
        "grid.index",
        "The plan itself is marked TBD. The bucket index rule comes from other text."),
    "index-management/tests/README.md": (
        "client.inventory_indexes",
        "The opening index tests and the hosted search cases have different prerequisites."),
    "initial-dns-seedlist-discovery/initial-dns-seedlist-discovery.md": (
        "client.uri_srv_domain",
        "The heading links to seed discovery and connection string tests."),
    "logging/logging.md": (
        "client.log_setup",
        "Logging assertions appear under multiple specifications."),
    "max-staleness/max-staleness.md": (
        "client.lag_cadence",
        "The companion file is named in inline code."),
    "message/OP_MSG.md": (
        "client.message_sizes",
        "Check the small and maximum-sized pair in a single request per write group."),
    "ocsp-support/ocsp-support.md": (
        "client.ocsp_revoked_staple",
        "The plan points to the private certificate status matrix."),
    "ocsp-support/tests/README.md": (
        "client.ocsp_required_unavailable",
        "Each of the 72 Linux cases has a private certificate chain and a fresh client and server."),
    "open-telemetry/open-telemetry.md": (
        "client.trace_on",
        "The companion covers tracing controls and operation attributes."),
    "polling-srv-records-for-mongos-discovery/polling-srv-records-for-mongos-discovery.md": (
        "client.uri_dns_host_limit",
        "Inspect the named host limit cases under polling."),
    "public-suffix-list/public-suffix-list.md": (
        "client.uri_psl_optional",
        "Track the optional implementation separately from domain validation."),
    "read-write-concern/read-write-concern.md": (
        "client.concern_reader",
        "Read and write helper omissions, overrides and inheritance. Separate response injection checks concern errors."),
    "retryable-reads/retryable-reads.md": (
        "client.fault_retry_read_limit",
        "Check the retry limit and endpoint separately."),
    "retryable-writes/retryable-writes.md": (
        "retry.repeat",
        "Include post-write reply loss and retry identity."),
    "server-discovery-and-monitoring/server-discovery-and-monitoring-tests.md": (
        "client.secondary_seed_discover",
        "Secondary-only seeds and topology choices. Separate from the JSON phases, error sequences and monitor timing."),
    "server-selection/server-selection-tests.md": (
        "client.helper_router_load",
        "The router sample addresses the prose section only."),
    "server-selection/server-selection.md": (
        "client.helper_router_load",
        "The plan points to a separate file with topology-dependent tests."),
    "sessions/driver-sessions.md": (
        "client.session_pool_discard",
        "Separate discarding sessions from reusing them."),
    "transactions-convenient-api/transactions-convenient-api.md": (
        "client.callback_failure",
        "A failed callback is distinct from a failed commit."),
    "transactions/transactions.md": (
        "client.transaction_two_routers",
        "Router tests need an independent routed deployment."),
    "uri-options/uri-options.md": (
        "client.uri_options",
        "Compare typed options as well as parse results."),
}


def reconcile(rows, rules, refs):
    plans = []
    seen = set()
    paths = {r["source"] for r in rows}
    for row in rows:
        for section in row.get("testPlans", ()):
            path = row["source"]
            name = path.removeprefix("drivers/")
            if name in seen or name not in EXAMPLES:
                raise ValueError("unreviewed or repeated driver test plan " + name)
            seen.add(name)
            first, last = section["lines"]
            links = set(section["links"])
            if not links <= paths:
                raise ValueError("unregistered test plan document " + name)
            example, note = EXAMPLES[name]
            direct = sorted({k for a, b, k in refs[path] if a <= last and b >= first})
            targets = sorted(p for p in links if any(key == example for _, _, key in refs[p]))
            if example is None:
                basis = "open"
                if direct:
                    raise ValueError("review new evidence for " + name)
            elif example not in rules:
                raise ValueError("missing test plan example " + example)
            elif example in direct:
                basis = "direct"
            elif targets:
                basis = "linked"
            else:
                # A family-level example must still cite the same specification family.
                family = path.rsplit("/", 1)[0] + "/"
                if not any(e.startswith(family) for e in rules[example]["evidence"]):
                    raise ValueError("unrelated test plan example " + example)
                basis = "related"
            plans.append({"source": path, "lines": [first, last], "links": sorted(links),
                          "direct": direct, "example": example, "basis": basis, "targets": targets, "note": note})
    if any("testPlans" in r for r in rows) and seen != EXAMPLES.keys():
        raise ValueError(f"missing driver test plans {sorted(EXAMPLES.keys() - seen)}")
    return plans


def markdown(revision, plans):
    counts = Counter(p["basis"] for p in plans)
    yield "### Driver test plans"
    yield ""
    yield (f"Of {len(plans)} headings, {counts['direct']} have an example that cites the plan directly, "
           f"{counts['linked']} point to a file cited by the example, and {counts['related']} "
           f"have only a related example in the same family. {counts['open']} have no selected example. "
           "Each row is an entry point for review. It gives no pass or completeness credit. "
           "See [how to read these links](README.md#driver-specification-sources).")
    yield ""
    yield "| Source plan | Source relationship | Example | Review notes |"
    yield "|---|---|---|---|"
    base = f"https://github.com/mongodb/specifications/blob/{revision}/source/"
    for row in plans:
        name = row["source"].removeprefix("drivers/")
        first, last = row["lines"]
        source = f"[{name} lines {first}–{last}]({base}{name}#L{first}-L{last})"
        example = f"`{row['example']}`" if row["example"] else "—"
        targets = [p.removeprefix("drivers/") for p in row["targets"]]
        basis = row["basis"]
        if basis == "linked":
            basis += " via " + ", ".join(f"[{p.split('/')[-1]}]({base}{p})" for p in targets)
        yield f"| {source} | {basis} | {example} | {row['note']} |"
    yield ""
