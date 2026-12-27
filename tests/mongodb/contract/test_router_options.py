import unittest

from mongo80 import router_options as opts
from mongo80.terms import Long, Violation, check


class RouterOptionTests(unittest.TestCase):
    def test_throttling_has_a_default_concern_but_no_converse(self):
        for flag in (True, False, None):
            self.assertTrue(opts.valid_concern(flag, False))
            self.assertEqual(opts.valid_concern(flag, True), flag is True)
        with self.assertRaises(ValueError):
            opts.valid_concern(1, True)

    def test_complete_batches_on_every_healthy_read(self):
        steps = [s for s in opts.reads().steps if "partial.complete" in s.rules]
        self.assertEqual([s.command for s in steps], ["find", "getMore"] * 3)
        for step, flag in zip(steps, (None, None, False, None, True, None), strict=True):
            self.assertEqual("allowPartialResults" in step.request, flag is not None)
            self.assertIs(step.request.get("allowPartialResults"), flag)
            cursor = step.expect.fields["cursor"]
            indicator = cursor.fields["partialResultsReturned"].pattern
            check(indicator, False, {})
            with self.assertRaises(Violation):
                check(indicator, True, {})
        with self.assertRaises(ValueError):
            opts.option(1)

    def test_driver_omits_default_and_forbids_inheritance(self):
        calls = [s for s in opts.client().steps if s.command == "find"]
        for call, flag in zip(calls, (None, False, True), strict=True):
            find, more = [ev["command"] for ev in call.expect.fields["events"]]
            start = {"find": call.request["collection"], "filter": {}, **call.request["opts"]}
            check(find, start, {})
            with self.assertRaises(Violation):
                check(find, {**start, "allowPartialResults": not flag}, {})
            resume = {"getMore": Long(4), "collection": call.request["collection"], "batchSize": Long(2)}
            check(more, resume, {})
            with self.assertRaises(Violation):
                check(more, {**resume, "allowPartialResults": True}, {})

    def test_rejected_move_has_boundary_and_data_controls(self):
        for plan, name in ((opts.chunk_flags(), "migration.chunk_flags"),
                           (opts.range_flags(), "migration.range_flags"),
                           (opts.throttle_conflict(), "migration.ignored")):
            moves = [i for i, s in enumerate(plan.steps) if name in s.rules]
            after = [s.command for s in plan.steps[max(moves) + 1:]]
            self.assertEqual(after[:3], ["mergeChunks", "split", "balancerStart"])
            self.assertIn("find", after)
            if name == "migration.ignored":
                step = plan.steps[moves[0]]
                self.assertEqual(step.review.rule, "migration.throttle")
                check(step.expect, {"ok": 1}, {})
                with self.assertRaises(Violation):
                    check(step.review.expect, {"ok": 1}, {})
                cmd = step.request
                self.assertIs(cmd["_secondaryThrottle"], False)
                self.assertIn("writeConcern", cmd)
            else:
                self.assertEqual([plan.steps[i].request["forceJumbo"] for i in moves], [True, False])
