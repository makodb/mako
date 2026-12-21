from dataclasses import replace
import unittest

import contract
import driver_model
from mongo80 import client_txn_opts as opts
from mongo80.terms import Long, Timestamp, Unsupported, Violation, check


class OptionTests(unittest.TestCase):
    def test_default_and_explicit_causal_flags(self):
        for explicit in (None, False, True):
            s = opts.Session([])
            if explicit is not None:
                s.configure("causal_consistency", explicit)
            for snapshot in (False, True, False):
                s.configure("snapshot", snapshot)
                self.assertEqual(s.causal, (not snapshot) if explicit is None else explicit)
        with self.assertRaises(Unsupported):
            s.configure("snapshot", 1)
        with self.assertRaises(Unsupported):
            s.configure("snapshot_time", Long(1))

    def test_clone_and_sparse_defaults_are_snapshots(self):
        calls = []
        s = opts.Session(calls)
        t = opts.Transaction(calls)
        opts.configure_transaction(t)
        s.install(t)
        second = opts.Session(calls, 1, s)
        t.set(opts.WRITE, 0)
        t.set(opts.LIMIT, 0)
        s.install(t)
        self.assertEqual(s.defaults[opts.WRITE], 0)
        self.assertEqual(s.defaults[opts.LIMIT], Long(30000))
        t.destroy()
        s.destroy()
        self.assertEqual(second.defaults[opts.WRITE], 1)
        with self.assertRaises(Unsupported):
            second.install(t)
        with self.assertRaises(Unsupported):
            t.inspect()
        with self.assertRaises(Unsupported):
            opts.Transaction([]).set(opts.LIMIT, 2**63)

    def test_times_require_snapshot_and_preserve_both_words(self):
        steps = opts.snapshot().steps
        starts = [s for s in steps if s.request["api"] == "mongoc_client_start_session"]
        self.assertEqual([s.expect.fields["success"] for s in starts], [False, False, True])
        for s in starts:
            self.assertEqual(set(s.request), {"api", "sessionSlot"})
        reads = [s for s in steps if s.request["api"] == "mongoc_client_session_get_snapshot_time"]
        self.assertEqual(len(reads), 2)
        for step in reads:
            for wrong in (Timestamp(1), Timestamp(1710000000 << 32), Timestamp(4)):
                with self.assertRaises(Violation):
                    check(step.expect, {"success": True, "events": [], "time": wrong}, {})

    def test_active_options_and_started_events_follow_the_same_precedence(self):
        steps = opts.inheritance().steps
        values = [s.expect.fields["value"] for s in steps
                  if s.request["api"] == "mongoc_session_opts_get_transaction_opts"]
        self.assertEqual([v and v[opts.READ] for v in values],
                         [None, "majority", "majority", None, "local", "local", None, "majority", "majority", None])
        starts = [s.request for s in steps if s.request["api"] == "mongoc_client_session_start_transaction"]
        self.assertEqual([s["transactionSlot"] for s in starts], [None, 1, None])
        self.assertTrue(all(set(s) == {"api", "transactionSlot"} for s in starts))
        events = [event["command"] for s in steps for event in s.expect.fields["events"]]
        self.assertEqual([e.fields["readConcern"]["level"] for e in events if "startTransaction" in e.fields],
                         ["majority", "local", "majority"])
        self.assertEqual([e.fields["maxTimeMS"] for e in events if "commitTransaction" in e.fields],
                         [Long(30000), Long(45000)])
        self.assertTrue(all("maxTimeMS" in e.absent for e in events if "abortTransaction" in e.fields))

    def test_only_the_registered_value_checks_can_run_without_a_server(self):
        plans = driver_model.local_plans()
        for h in opts.histories():
            self.assertEqual(h in plans, h.profile == "standalone")
            with self.assertRaisesRegex(ValueError, "invalid settings lifetime"):
                contract.validate([replace(h, steps=h.steps[1:])], contract.rulebook(), "client")
