"""Published transaction prose cases and their separate driver witnesses."""

import re

TX = "drivers/transactions/tests/README.md"
CONVENIENT = "drivers/transactions-convenient-api/tests/README.md"
TEST = "src/libmongoc/tests/test-mongoc-with-transaction.c"
CALLBACKS = "src/libmongoc/doc/mongoc_client_session_with_transaction_cb_t.rst"


def link(suite, name, rule, profile="replica", witness="libmongoc"):
    return {"suite": suite, "history": name, "rule": "client." + rule, "profile": profile, "driver": witness}


def cases():
    # Preserve the source numbering even where the parent grouping has
    # no number. Each of the three bullet points has a distinct trigger.
    def pin(which, rule):
        return link("transaction-selection", "driver-txn_placement_sample_" + which,
                    "transaction_select_" + rule, "two-routers")

    def pool(when, rule):
        return link("transaction-pool", "helper-cleared-" + when, "helper_" + rule, "test-replica", "Rust")

    def result(name, action, rule):
        return [link("callback-results", "helper-callback-" + name, "helper_callback_" + name, witness="PyMongo"),
                link("callbacks", "driver-txn_callback_" + action, rule)]

    def deadline(when, rule):
        return link("transaction-timeout", "native-driver-txn_timeout_" + when,
                    "fault_" + rule + "_deadline", "test-replica")

    return [
        ("new", TX, 21, 47, "1. Test that starting a new transaction", [pin("new", "new")]),
        ("plain", TX, 49, 74, "2. Test non-transaction operations", [pin("plain", "plain")]),
        ("pool", TX, 76, 79, "## PoolClearedError Prose Test",
         [pool("transaction", "transaction_pool"), pool("ordinary", "pool_control")]),
        ("collection", TX, 86, 96, "### 1.0 Write concern not inherited", [
            link("transaction-defaults", "driver-txn_collection_default_" + name, "transaction_collection_default")
            for name in ("ordinary", "majority")]),
        ("error", CONVENIENT, 16, 20, "### Callback Raises a Custom Error",
         result("error", "reject", "callback_failure")),
        ("value", CONVENIENT, 22, 25, "### Callback Returns a Value",
         result("value", "return", "callback")),
        ("callback", CONVENIENT, 32, 34, "- If the callback raises an error", [deadline("callback", "callback")]),
        ("unknown", CONVENIENT, 35, 37, "- If committing raises an error with the `UnknownTransactionCommitResult`",
         [deadline("unknown", "commit_uncertain")]),
        ("transient", CONVENIENT, 38, 42, "- If committing raises an error with the `TransientTransactionError`",
         [deadline("transient", "commit_transient")]),
        ("backoff", CONVENIENT, 50, 111, "### Retry Backoff is Enforced",
         [link("transaction-backoff", "native-driver-txn_paired_backoff", "fault_transaction_backoff", "test-replica")]),
    ]


def entries():
    for key, path, first, last, _, links in cases():
        row = {"case": key, "section": f"{path}#L{first}-L{last}", "links": links}
        if key == "backoff":
            row["cTest"] = f"libmongoc/{TEST}#L212-L217"
        elif key in ("callback", "unknown", "transient"):
            row["cTest"] = f"libmongoc/{TEST}#L205-L211"
        elif key == "value":
            row["booleanStatus"] = f"libmongoc/{CALLBACKS}#L11-L30"
        yield row


def extract(docs, root):
    for _, path, first, last, marker, _ in cases():
        lines = docs[path].splitlines()
        if not lines[first - 1].startswith(marker) or len(lines) < last:
            raise ValueError("review transaction test section " + marker)
    test = (root / TEST).read_text().splitlines()
    for line, name in ((207, "timeout"), (214, "retry_backoff_is_enforced_prose")):
        if test[line - 1].strip() != f"test_with_transaction_{name},":
            raise ValueError("review C transaction test registrations")
    if "typedef bool (*mongoc_client_session_with_transaction_cb_t)" not in (root / CALLBACKS).read_text():
        raise ValueError("review transaction result type")
    return list(entries())


def validate(rows, suites, rules):
    if list(rows) != list(entries()):
        raise ValueError("changed transaction prose trace")
    covered = {k: set() for k in suites}
    for _, path, first, last, _, links in cases():
        for site in links:
            suite, name, key = site["suite"], site["history"], site["rule"]
            matches = [p for p in suites.get(suite, ()) if p.name == name]
            if (len(matches) != 1 or matches[0].profile != site["profile"] or key not in rules
                    or not any(key in s.rules for s in matches[0].steps)):
                raise ValueError("missing transaction rule site " + key)
            if not any(int(m[1]) <= last and first <= int(m[2]) for ref in rules[key]["evidence"]
                       if (m := re.fullmatch(re.escape(path) + r"#L(\d+)-L(\d+)", ref))):
                raise ValueError("missing transaction prose citation " + key)
            covered[suite].add(name)
    for suite, names in covered.items():
        if suite == "callbacks":
            continue  # The general callback suite also has independent controls.
        if {p.name for p in suites[suite] if p.name.startswith(("driver-", "helper-", "native-"))} != names:
            raise ValueError("unmapped transaction program " + suite)
    return suites
