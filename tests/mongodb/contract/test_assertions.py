from collections import Counter
from copy import deepcopy
import unittest

import contract
import obligations
import published_crud
import sources
import unified


class PublishedAssertionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = sources.rows("unified")
        cls.entries = sources.rows("assertions")
        cls.sites = [s for e in cls.entries for s in e["sites"]]

    def test_each_count_reconciles_even_for_an_empty_event_group(self):
        summary = obligations.summarize(self.rows, self.entries)
        self.assertEqual(sum(summary["total"].values()), 8705)
        self.assertEqual(summary["total"]["ignored"], 2)
        self.assertEqual(sum(summary["byKind"]["messages"].values()), 144)
        self.assertEqual(sum(1 for s in self.sites if s["kind"] == "eventGroups" and s["count"] == 0), 76)
        count = Counter()
        for row in self.rows:
            count.update(row["expectations"])
        self.assertEqual(Counter(s["kind"] for s in self.sites), count)
        self.assertEqual({s["status"] for s in self.sites}, set(obligations.STATES) - {"open", "partial"})
        self.assertEqual(summary["total"].get("open", 0), 0)

    def test_thread_and_transaction_pointers_address_the_nested_operation(self):
        for parent, suffix in (("runOnThread", "/arguments/operation"),
                               ("withTransaction", "/arguments/callback/0")):
            entry = next(e for e in self.entries if any(suffix in s["path"] for s in e["sites"]))
            child = next(s for s in entry["sites"] if suffix in s["path"])
            base = child["path"].split(suffix)[0]
            self.assertIn(parent, [s["subject"] for s in entry["sites"] if s["path"].startswith(base)])
        row = {"testIndex": 0, "suite": "example.json", "gate": "candidate"}
        item = {"name": "find", "expectResult": [], "ignoreResultAndError": True}
        with self.assertRaisesRegex(ValueError, "conflicting"):
            obligations.extract(row, {}, [("/operations/0", item)])

    def test_observer_coverage_is_distinct_from_connection_pool_delivery(self):
        entry, = [e for e in self.entries if e["suite"].startswith("mongodb-handshake/")]
        row, = [r for r in self.rows if r["suite"] == entry["suite"]]
        primary = dict(row)
        del primary["poolObserver"]
        for s in entry["sites"]:
            if s.get("channel") == "cmap":
                self.assertEqual((s["status"], s["basis"]), ("modeled", "poolEvents"))
                self.assertEqual(s["observerHistory"], row["poolObserver"]["history"])
                self.assertEqual(obligations.disposition(primary, s), ("partial", "singleSocket"))
            elif s.get("channel") == "command":
                self.assertEqual((s["status"], s["basis"]), ("modeled", "commandEvents"))
        missing = next(e for e in self.entries if e["suite"].startswith("gridfs/") and e["testIndex"] == 5)
        self.assertEqual([(s["kind"], s["status"]) for s in missing["sites"]],
                         [("error", "modeled"), ("outcome", "modeled"), ("outcome", "modeled")])
        self.assertEqual(missing["sites"][0]["basis"], "publicHelper")

    def test_no_credit_from_a_case_link_alone(self):
        site = {"kind": "result", "subject": "find"}
        row = {"suite": "extra/example.json", "gate": "candidate", "history": "example", "checked": ["results"]}
        self.assertEqual(obligations.disposition(row, site), ("open", None))
        with self.assertRaisesRegex(ValueError, "unverified assertion"):
            obligations.disposition({**row, "suite": "causal_consistency/a.json", "checked": []}, site)
        self.assertEqual(obligations.disposition({"gate": "other-version"}, site), ("gated", None))

    def test_versioned_calls_and_stream_episodes_have_operation_and_event_checks(self):
        for prefix, count, event_basis in (("versioned_api/", 41, "started"),
                                           ("change_streams/unified/change-streams-pre_and_post_images.", 10, "startedFields")):
            entries = [e for e in self.entries if e["suite"].startswith(prefix)]
            self.assertEqual(len(entries), count)
            for entry in entries:
                for site in entry["sites"]:
                    self.assertEqual(site["status"], "modeled")
                    if site["kind"] in ("events", "eventGroups"):
                        self.assertEqual(site["basis"], event_basis)
                    if site["kind"] == "success":
                        self.assertEqual(site["basis"], "operationStatus")
        statuses = Counter(s["basis"] for e in entries for s in e["sites"])
        self.assertEqual(statuses, Counter(operationStatus=30, startedFields=20, resultFields=8, serverError=2))

    def test_channels_and_case_identity_are_checked_even_when_unmodeled(self):
        row, entry = next((r, e) for r, e in zip(self.rows, self.entries, strict=True)
                          if "history" not in r and r["expectations"].get("events", 0))
        wrong = deepcopy(entry)
        child = next(s for s in wrong["sites"] if s["kind"] == "events")
        child["channel"] = "command" if child["channel"] != "command" else "cmap"
        with self.assertRaisesRegex(ValueError, "channel"):
            obligations.check_case(row, wrong)
        with self.assertRaisesRegex(ValueError, "identity"):
            obligations.check_case(row, dict(entry, testIndex=bool(entry["testIndex"])))

    def test_view_count_includes_setup_and_all_three_started_commands(self):
        sites, = [e["sites"] for e in self.entries if e["suite"] == "crud/unified/estimatedDocumentCount.json"
                  and any(s["subject"] == "dropCollection" for s in e["sites"])]
        self.assertEqual([s["status"] for s in sites], ["modeled"] * 7)
        self.assertEqual([s["basis"] for s in sites[-3:]], ["viewDropped", "viewCreated", "countStartedFields"])

    def test_observed_sorted_write_callbacks_and_alternative_write_result(self):
        for name in ("replaceOne-sort", "updateOne-sort", "arrayFilters"):
            suite = f"crud/unified/bulkWrite-{name}.json"
            entry, = [e for e in self.entries if e["suite"] == suite and e["testIndex"] == 0]
            if name == "arrayFilters":
                self.assertEqual([(s["kind"], s["status"]) for s in entry["sites"]
                                  if s["basis"] == "publishedChoice"], [("result", "modeled"), ("outcome", "modeled")])
            else:
                events = [s for s in entry["sites"] if "channel" in s]
                self.assertEqual([s["status"] for s in events], ["modeled"] * 3)
                self.assertEqual([s["basis"] for s in events], ["replyFields", "startedFields", "replyFields"])
        data = {"createEntities": [{"client": {"id": "c", "observeEvents": ["commandStartedEvent",
                                                                           "commandSucceededEvent"]}}]}
        group = {"client": "c", "events": [{"commandSucceededEvent": {}}, {"commandStartedEvent": {}}]}
        with self.assertRaisesRegex(ValueError, "callback order"):
            published_crud.observer(data, {"expectEvents": [group]})

    def test_a_scripted_fault_never_claims_the_server_installed_a_failpoint(self):
        sites = [s for s in self.sites if s["subject"] == "failPoint" and "basis" in s]
        self.assertTrue(sites)
        import native_links
        controls = [p.name for p in (*native_links.registered().values(), *native_links.discovery().values())]
        from mongo80 import pool_faults
        controls.extend(p.name for p in pool_faults.published() for _ in pool_faults.positions(p))
        from mongo80 import auth_retries
        controls.extend(p.name for p in auth_retries.published())
        from mongo80 import auth_monitor
        controls.extend(p.name for p in auth_monitor.histories())
        from mongo80 import lb_programs
        controls.extend(p.name for p in lb_programs.histories() if "disable" in p.steps[0].request)
        from mongo80 import replica, vault_writes
        from mongo80 import oidc
        controls.extend(p.name for p in oidc.histories() for s in p.steps if "oidcControl" in s.request)
        controls.extend(p.name for p in vault_writes.histories(sources.rows("vault_keys"))
                        if p.profile == replica.VAULT_FAULTS)
        self.assertCountEqual(controls, [s["serverHistory"] for s in sites if "serverHistory" in s])
        for site in sites:
            if "serverHistory" in site:
                self.assertEqual((site["status"], site["basis"]), ("modeled", "serverInstallation"))
            else:
                self.assertEqual(site["status"], "partial")
                self.assertNotEqual(site["basis"], "serverInstallation")

    def test_wrong_path_missing_label_and_status_change_fail(self):
        row, entry = next((r, e) for r, e in zip(self.rows, self.entries, strict=True)
                          if r["suite"].startswith("mongodb-handshake/"))
        for mutation in ({"status": "partial"}, {"basis": "commandEvents"}, {"count": 2},
                         {"observerHistory": "unrelated-pool"},
                         {"path": "/tests/0/expectEvents/9"}, {"ignoreExtra": 1}):
            wrong = deepcopy(entry)
            group = next(s for s in wrong["sites"] if s["kind"] == "eventGroups" and s["channel"] == "cmap")
            group.update(mutation)
            with self.assertRaises(ValueError):
                obligations.check_case(row, wrong)
        for mutation in ({"path": "/tests/0/operations/5/expectResult"},
                         {"path": "/tests/0/operations/0/arguments/callback/0/expectResult"}):
            wrong = deepcopy(entry)
            wrong["sites"][0].update(mutation)
            with self.assertRaises(ValueError):
                obligations.check_case(row, wrong)
        with self.assertRaises(ValueError):
            obligations.summarize([row, row], [entry, entry])
        with self.assertRaises(ValueError):
            obligations.summarize([row], [])
