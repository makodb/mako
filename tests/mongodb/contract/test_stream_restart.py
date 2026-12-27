import unittest

import contract
from mongo80 import stream_restart as s
from mongo80.terms import Long, Ref, Unsupported, Violation, check


def selected(plan, suffix):
    return [step for step in plan.steps if "stream." + suffix in step.rules]


def event(step):
    return step.expect.fields["cursor"].fields["nextBatch"][0].fields


class RestartTests(unittest.TestCase):
    def test_filtered_final_batch_is_not_an_ordinary_empty_poll(self):
        for operation in ("rename", "drop", "dropDatabase"):
            for before in (False, True):
                plan = s.history(operation, True, before)
                last, = selected(plan, "filtered_end")
                token = {"_data": "opaque"}
                answer = {"id": Long(0), "ns": last.request["$db"] + "." + last.request["collection"],
                          "nextBatch": [], "postBatchResumeToken": token}
                env = {last.request["getMore"].name: Long(12)}
                check(last.pending, {"ok": 1, "cursor": dict(answer, id=Long(12))}, env)
                with self.assertRaises(Violation):
                    check(last.pending, {"ok": 1, "cursor": answer}, env)
                for wrong in ({"id": Long(12)}, {"id": 0}, {"postBatchResumeToken": {}},
                              {"nextBatch": [{"operationType": "invalidate"}]}):
                    with self.assertRaises(Violation):
                        check(last.expect, {"ok": 1, "cursor": {**answer, **wrong}}, env)
                check(last.expect, {"ok": 1, "cursor": answer}, env)
                restart, = selected(plan, "restart_name")
                token_ref = restart.request["pipeline"][0]["$changeStream"]["startAfter"]
                self.assertEqual(env[token_ref.name], token)
                reject, = selected(plan, "resume_invalid")
                self.assertEqual(reject.request["pipeline"][0], {"$changeStream": {"resumeAfter": token_ref}})
                for step in plan.steps:
                    if step.command == "aggregate":
                        self.assertEqual(step.request["pipeline"][1:], [{"$match": {"operationType": "insert"}}])

    def test_watch_follows_the_name_and_skips_prior_data(self):
        plans = contract.compile_plans("stream-restart")
        self.assertEqual(len(plans), 14)
        for plan in plans:
            first, last = selected(plan, "insert")
            self.assertEqual(event(first)["documentKey"], event(last)["documentKey"])
            self.assertEqual(event(first)["ns"], event(last)["ns"])
            with self.assertRaises(Violation):
                check(event(last)["fullDocument"], event(first)["fullDocument"], {})
            if "rename" in plan.name:
                actual = event(last)["ns"].fields
                with self.assertRaises(Violation):
                    check(event(last)["ns"], dict(actual, coll="moved"), {})
            for dead in selected(plan, "dead"):
                check(dead.expect, {"ok": 0, "code": 43, "errmsg": "closed"}, {})
                with self.assertRaises(Violation):
                    check(dead.expect, {"ok": 0, "code": 2, "errmsg": "other"}, {})

    def test_each_drop_has_its_own_position_and_closed_cursor(self):
        for before in (False, True):
            plan = s.history("drop", False, before, twice=True)
            replay = selected(plan, "again")
            self.assertEqual([event(t)["operationType"] for t in replay], ["drop", "invalidate"])
            tokens = [Ref(event(t)["_id"].name) for t in selected(plan, "invalidate")]
            self.assertEqual(len(set(tokens)), 2)
            self.assertEqual(tokens, [step.request["pipeline"][0]["$changeStream"]["startAfter"]
                                      for step in selected(plan, "restart_name")])
            for last, dead in zip(selected(plan, "invalidate"), selected(plan, "dead"), strict=True):
                self.assertEqual(last.request["getMore"], dead.request["getMore"])
                self.assertEqual(last.expect.fields["cursor"].fields["id"], Long(0))
        with self.assertRaises(Unsupported):
            s.history("rename", True, True, twice=True)
        with self.assertRaises(Unsupported):
            s.Restart("unknown", False).restart(Ref("missing"))
