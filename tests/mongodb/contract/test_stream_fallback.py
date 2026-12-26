from dataclasses import replace
import unittest

from mongo80 import aggregate_stream as live, stream_fallback as peer
from mongo80.client import Client
from mongo80.terms import Long, Unsupported, Violation, check


def exchanges(plan):
    return [e for s in plan.steps for e in s.expect.fields["events"]]


class StreamFallback(unittest.TestCase):
    def test_live_cursor_is_lazy_and_retains_ownership(self):
        for plan in live.histories():
            self.assertTrue(live.registered(plan))
            self.assertFalse(live.registered(replace(plan, steps=plan.steps[:-1])))
            start = plan.steps[1]
            self.assertTrue(start.request["keepCursor"])
            self.assertEqual(start.expect.fields["events"], [])
            self.assertEqual(plan.steps[2].expect.fields["id"], Long(0))
            self.assertEqual([e["name"] for e in exchanges(plan)],
                             ["insert", "aggregate", "getMore", "insert", "getMore", "killCursors", "find"])
            self.assertFalse(plan.steps[3].expect.fields["advanced"])
            self.assertTrue(plan.steps[8].expect.fields["advanced"])
            self.assertEqual(plan.steps[8].expect.fields["row"].name, plan.steps[9].expect.fields["row"].name)
            self.assertEqual("documents" in plan.steps[7].request, plan.name.endswith("_match"))
        with self.assertRaises(Unsupported):
            Client("single").insert([{"_id": 1}, {"_id": 2}])

    def test_error_ownership_and_empty_continuation(self):
        self.assertEqual(len({c.name for c in peer.CASES}), 16)
        for case in peer.CASES:
            plan, replies = case.compile()
            sent = exchanges(plan)
            self.assertEqual(len(replies), len(sent))
            self.assertEqual(sent[-1]["name"], "endSessions")
            self.assertEqual({k for s in plan.steps for k in s.rules}, set(case.rules))
            self.assertFalse(set(s.request["api"] for s in plan.steps) - set(peer.APIS))
            if case.api == "watch":
                continue
            expected = [case.api, "getMore", "getMore"]
            if case.shape == "fault":
                expected.append("killCursors")
                self.assertEqual(plan.steps[-3].expect.fields["reply"], peer.FAILURE)
            else:
                self.assertNotIn("_id", plan.steps[-4].expect.fields["row"])
            self.assertEqual([e["name"] for e in sent[:-1]], expected)
            self.assertFalse(plan.steps[2].expect.fields["advanced"])
            self.assertTrue(plan.steps[3].expect.fields["more"])
            self.assertEqual(plan.steps[4].expect.fields["id"], replies[1]["cursor"]["id"])
            self.assertFalse(plan.steps[5].expect.fields["failed"])

    def test_time_token_and_absent_positions_are_exclusive(self):
        positions = {"saved": {"startAtOperationTime": peer.FIRST}, "missing": {},
                     "explicit": {"startAtOperationTime": peer.EXPLICIT}, "batch": {"resumeAfter": peer.TOKEN}}
        for name, expected in positions.items():
            plan, script = peer.Case("watch", name, True).compile()
            sent = exchanges(plan)
            self.assertEqual([e["name"] for e in sent],
                             ["aggregate", "getMore", "killCursors", "aggregate", "endSessions"])
            self.assertEqual("operationTime" in script[0], name != "missing")
            self.assertEqual("postBatchResumeToken" in script[0]["cursor"], name == "batch")
            original = sent[0]["command"].fields["pipeline"]
            body = sent[3]["command"].fields["pipeline"]
            self.assertEqual(body[1:], original[1:])
            self.assertEqual(body[0], {"$changeStream": expected})
            for alt in (*positions.values(), {"startAfter": peer.TOKEN}):
                if alt != expected:
                    with self.assertRaises(Violation):
                        check(body, [{"$changeStream": alt}, *body[1:]], {})
            self.assertEqual(plan.steps[3].expect.fields["token"], script[3]["cursor"]["firstBatch"][0]["_id"])
        for bad in (("watch", "drain"), ("aggregate", "saved"), ("find", "missing"), ("x", "fault")):
            with self.assertRaises(Unsupported):
                peer.Case(*bad)
