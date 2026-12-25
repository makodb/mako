from dataclasses import replace
import unittest

import contract
from mongo80 import api_stable_shared as m
from mongo80.terms import Long, Ref
import run
import sources
import stable_fields


class StableShared(unittest.TestCase):
    def test_command_ownership_of_the_statement_identifier(self):
        fields, by_command = stable_fields.inventory(sources.rows("declarations"))
        generic, = (i for i, f in enumerate(fields) if f["command"] == "*" and f["path"] == "stmtId")
        for name in ("insert", "findAndModify"):
            self.assertNotIn(generic, by_command[name])
        for name in ("find", "commitTransaction"):
            self.assertIn(generic, by_command[name])
        steps = m.transaction("snapshot").steps
        self.assertEqual([s.request["stmtId"] for s in steps if "stmtId" in s.request], [0, 1, 2])

    def test_all_generic_stable_declarations_have_a_strict_candidate(self):
        rows = sources.rows("declarations")
        fields, _ = stable_fields.inventory(rows)
        programs = {h.name: ("all", h) for module in contract.API_OPTIONS for h in module.histories(driver=False)}
        expected = {i for i, field in enumerate(fields) if field["command"] == "*"}
        sites = stable_fields.collect(programs, rows, set())["sites"]
        planned = {i for s in sites for i in s["fields"]}
        self.assertEqual(len(expected), 20)
        self.assertEqual([fields[i]["path"] for i in expected - planned], [])

    def test_only_replay_has_singular_receipt(self):
        for profile in ("replica", "router"):
            h = m.retry(profile)
            first, again, read = h.steps[1:4]
            self.assertEqual(first.request, again.request)
            self.assertIs(type(first.request["txnNumber"]), Long)
            self.assertIn("retriedStmtId", first.expect.absent)
            self.assertIn("retriedStmtIds", again.expect.absent)
            self.assertEqual(again.expect.fields["retriedStmtId"], first.request["stmtId"])
            self.assertEqual(read.expect.fields["cursor"].fields["firstBatch"], [{"_id": 1, "x": 1}])
            self.assertTrue(run.independent_tail(h, 2))
            self.assertFalse(run.independent_tail(replace(h, steps=h.steps[:-1]), 2))

    def test_cluster_time_is_carried_from_the_same_history(self):
        h = m.clock("replica")
        seed, read = h.steps
        saved = seed.expect.fields["$clusterTime"]
        carry = read.request["$clusterTime"]
        for k in ("keyId", "hash"):
            original = saved["signature"][k]
            self.assertEqual(carry["signature"][k], Ref(original.name, original.kind))
        self.assertFalse(run.independent_tail(h, 1))

    def test_deprecation_switch_and_mode_are_explicit(self):
        for option in (False, True):
            h = m.application("nearest", option, driver=True)
            insert, first, last = h.steps[1:]
            for step in h.steps[1:]:
                mode, body = stable_fields.admitted(step)
                self.assertEqual(mode, "client")
                self.assertIs(body["apiDeprecationErrors"], option)
            self.assertEqual(insert.request["command"]["maxTimeMS"], 60000)
            self.assertEqual(first.request["command"]["$readPreference"], {"mode": "nearest"})
            self.assertNotIn("$readPreference", last.request["command"])
