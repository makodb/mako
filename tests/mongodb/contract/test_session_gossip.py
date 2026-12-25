import unittest

import contract
from mongo80 import session_gossip as model
from mongo80.terms import Binary, Long, Timestamp, Violation, check


class SessionGossip(unittest.TestCase):
    def test_two_calls_and_one_reply_binding(self):
        plans = contract.compile_plans(model.SUITE)
        self.assertEqual(plans, list(model.histories()))
        self.assertEqual(len(plans), 8)
        self.assertEqual({(p.profile, p.steps[0].command) for p in plans},
                         {(p, m) for p in model.PROFILES for m in model.METHODS})
        for plan in plans:
            first, second = plan.steps
            self.assertEqual(first.request["api"], second.request["api"])
            self.assertEqual(first.command, second.command)
            self.assertTrue(first.request["observeTimes"] and second.request["observeTimes"])
            event, = second.expect.fields["events"]
            self.assertEqual(event["command"].fields["$clusterTime"], model.RECEIVED)

    def test_full_time_document_is_forwarded(self):
        first, second = next(model.histories()).steps
        reply = first.expect.fields["clocks"][0]
        sent = second.expect.fields["events"][0]["command"].fields["$clusterTime"]
        signature = {"hash": Binary(b"a" * 20), "keyId": Long(1)}
        clock = {"clusterTime": Timestamp(123), "signature": signature}
        bindings = {}
        check(reply, {"$clusterTime": clock}, bindings)
        check(sent, clock, bindings)
        for change in ({"clusterTime": Timestamp(124)}, {"signature": {**signature, "keyId": Long(2)}},
                       {"signature": {**signature, "hash": Binary(b"b" * 20)}}, {"signature": None}):
            with self.assertRaises(Violation):
                check(sent, {**clock, **change}, bindings)
