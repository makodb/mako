import unittest
from dataclasses import replace

from mongo80 import api_stable_exchange as exchange, api_stable_hello as hello
from mongo80 import api_stable_txn as txn, certificate_users as cert
import sources
import stable_fields as stable
import stable_visibility as visibility


class ControlledVisibility(unittest.TestCase):
    def setUp(self):
        rows = sources.rows("declarations")
        programs = [hello.metadata(), hello.observed(), hello.ordinary("internalClient", driver=False),
                    exchange.producer(True), exchange.external_range(True, driver=True),
                    txn.wire("pair", txn.child_sessions.BOTH, "commit"), txn.client(True, level="local"),
                    *cert.strict_cases(driver=False), *cert.strict_cases(driver=True)]
        self.programs = {p.name: ("all", p) for p in programs}
        self.rows = rows
        self.fields, _ = stable.inventory(rows)
        sites = stable.collect(self.programs, rows, set())["sites"]
        # Keep only the declarations in this fixture. The matrix test
        # separately enforces the exact difference across all programs.
        pairs = {(p.command, path) for p in visibility.PAIRS for path in p.paths}
        ids = {i for i, f in enumerate(self.fields) if (f["command"], f["path"]) in pairs}
        self.sites = [{**s, "fields": [i for i in s["fields"] if i in ids]} for s in sites]

    def test_step_failures_are_independent(self):
        pair = visibility.PAIRS[0]
        results = visibility.validate(self.programs, self.rows, self.sites, {pair.client})
        self.assertTrue(results[0]["wire"]["passed"])
        self.assertFalse(results[0]["client"]["passed"])
        names = set(self.programs)
        visibility.reconcile(results, self.fields, self.sites, names, {pair.client})
        with self.assertRaisesRegex(ValueError, "changed attribution"):
            visibility.reconcile(results, self.fields, self.sites, names, {pair.wire})

    def test_failed_client_success_is_still_planned(self):
        site = next(s for s in self.sites if s["mode"] == "routed")
        field = next(i for i, f in enumerate(self.fields) if f["path"] == "lsid.uid" and f["command"] == "*")
        site.update(fields=[field], passed=False)
        with self.assertRaisesRegex(ValueError, "unexplained difference"):
            visibility.validate(self.programs, self.rows, self.sites, set())

    def test_reject_visible_marker_and_unconstrained_plain_greeting(self):
        plan = self.programs[visibility.GREETING][1]
        marker = plan.steps[10].expect.fields["events"][0]["command"]
        marker["hello"] = 1
        with self.assertRaisesRegex(ValueError, "redacted event"):
            visibility.validate(self.programs, self.rows, self.sites, set())
        marker.clear()
        event = plan.steps[9].expect.fields["events"][0]
        event["command"] = replace(event["command"], absent=())
        with self.assertRaisesRegex(ValueError, "internal fields"):
            visibility.validate(self.programs, self.rows, self.sites, set())
