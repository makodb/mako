from dataclasses import replace
import unittest

from mongo80 import retry_selection as peer
from mongo80.terms import Long, Unsupported, Violation, check
from private_profiles import peer_relation


class RetrySelection(unittest.TestCase):
    def test_selection_has_no_command_until_success(self):
        self.assertEqual(len({c.name for c in peer.CASES}), 22)
        for case in peer.CASES:
            plan, replies = case.compile()
            call, = plan.steps
            outcome = call.expect.fields
            self.assertTrue(call.request["selectionCheck"])
            self.assertEqual(bool(case.hello()), case.previous)
            self.assertEqual(len(replies), int(case.previous))
            self.assertEqual(len(outcome["events"]), int(case.previous))
            self.assertEqual(plan.retry_reads, case.enabled and case.verb in peer.READS)
            self.assertEqual(plan.retry_writes, case.enabled and case.verb in peer.WRITES)
            if not case.previous:
                self.assertTrue(outcome["error"].fields["selectionFailure"])
                continue
            event, = outcome["events"]
            self.assertEqual(event["name"], case.verb)
            self.assertEqual(outcome["error"].fields["selectionFailure"], case.release)
            if plan.retry_writes:
                self.assertEqual(event["command"].fields["txnNumber"], Long(1))
            else:
                self.assertIn("txnNumber", event["command"].absent)
            self.assertEqual("errorLabels" in replies[0], case.verb in peer.WRITES)

    def test_reselection_uses_the_same_external_inputs(self):
        for verb in peer.READS:
            public = peer.Case(verb, True)
            secondary = replace(public, release=True)
            one, two = public.compile(), secondary.compile()
            self.assertEqual(peer_relation((peer.SUITE, public, *one), (peer.SUITE, secondary, *two)),
                             "same calls and replies")
            old = one[0].steps[0].expect.fields
            new = two[0].steps[0].expect.fields
            with self.assertRaises(Violation):
                check(old["errorReply"], {}, {}, "lost server reply")
            with self.assertRaises(Violation):
                check(new["errorReply"], one[1][0], {}, "retained server reply")
            self.assertEqual(old["error"].fields["code"], 91)
            self.assertEqual(new["error"].fields["code"], 13053)

    def test_only_retried_reads_get_a_release_prediction(self):
        for args in (("insert", True, True), ("find", False, True), ("aggregate", True, False)):
            with self.assertRaises(Unsupported):
                peer.Case(*args, release=True)
