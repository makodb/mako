import unittest
from dataclasses import replace

import driver
import run
from mongo80 import bulk_pages as b, replica, stable_client
from mongo80.terms import Long, Violation, check


class BulkPages(unittest.TestCase):
    def test_link_cursor_to_get_more_and_require_exhaustion(self):
        call = b.bulk("t")
        fields = call.expect.fields
        start, end = [r["reply"].fields["cursor"].fields for r in fields["serverReplies"]]
        self.assertEqual([start["firstBatch"][0].fields["idx"], end["nextBatch"][0].fields["idx"]], [0, 1])
        more = fields["events"][1]["command"].fields["getMore"]
        env = {}
        check(start["id"], Long(99), env)
        check(more, Long(99), env)
        for pattern, value in ((more, Long(98)), (end["id"], Long(99)), (end["id"], 0)):
            with self.assertRaises(Violation):
                check(pattern, value, env)
        self.assertEqual([v["upsertedId"] for v in fields["result"]["updateResults"].values()], list(b.KEYS))

    def test_standalone_and_isolated_transactions(self):
        plans = list(stable_client.ordinary(b.clients()))
        groups = list(run.deployments([replica.bootstrap(), *plans]))
        self.assertEqual([len(g) for profile, g in groups if profile == "replica"], [2, 2])
        for case, n in zip(plans, (1, 1, 0), strict=True):
            self.assertTrue(b.registered(case))
            self.assertEqual([r.expect.fields["reply"].fields["n"].value for r in case.steps[-2:]], [n, n])
            call, = [s for s in case.steps if s.command == "bulkWrite"]
            first, more = [e["command"].fields for e in call.expect.fields["events"]]
            if case.profile == "replica":
                self.assertTrue(first["startTransaction"])
                self.assertNotIn("startTransaction", more)
                self.assertEqual((first["lsid"], first["txnNumber"]), (more["lsid"], more["txnNumber"]))
                self.assertIs(more["autocommit"], False)

    def test_observation_does_not_allow_control_or_mutated_plan(self):
        h = next(stable_client.ordinary(b.clients()))
        first, call, *tail = h.steps
        driver.connection_string(31110, h, None)
        for key in ("failPointControl", "defaultClient", "poolOptions", "observeAttempts"):
            changed = replace(call, request={**call.request, key: True})
            with self.assertRaisesRegex(ValueError, "unregistered bulk cursor"):
                driver.connection_string(31110, replace(h, steps=(first, changed, *tail)), None)
