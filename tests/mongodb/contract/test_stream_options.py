from dataclasses import replace
from itertools import permutations
from unittest.mock import patch
import unittest

import bsoncodec
import driver
from mongo80 import stream_comments, stream_deferred, stream_initial
from mongo80.terms import Long, Timestamp, Unsupported, Violation, check, same_pattern


class StreamOptionTests(unittest.TestCase):
    def test_conflict_matrix_and_actual_bound_call(self):
        expected = set(permutations(stream_initial.OPTIONS, 2)) | {stream_initial.OPTIONS}
        seen = {scope: set() for scope in stream_deferred.SCOPES}
        for plan in stream_initial.conflicts():
            index, = [i for i, step in enumerate(plan.steps) if stream_initial.FORWARD in step.rules]
            watch = plan.steps[index]
            scope = watch.request["api"].split("_")[1]
            env = {}
            with patch.object(driver, "_live_calls", side_effect=lambda binary, uri, plan, fn: fn):
                encode = driver.live_watch_constraint(None, 22051, plan, env)
                with self.assertRaises(Violation):
                    encode(index)
                env.update(previousEvent={"token": 1}, previousTime=Timestamp(5 << 32))
                opts = bsoncodec.decode(encode(index))["opts"]
            positions = tuple(k for k in opts if k in stream_initial.OPTIONS)
            self.assertNotIn(positions, seen[scope])
            seen[scope].add(positions)
            for key in positions:
                self.assertEqual(opts[key], env["previousTime" if key == "startAtOperationTime" else "previousEvent"])
            after = plan.steps[index + 1:index + 4]
            self.assertEqual([s.request["api"] for s in after],
                             ["mongoc_change_stream_" + k for k in ("error_document", "next", "error_document")])
            self.assertTrue(all(not step.expect.fields["events"] for step in after))
            code = 40674 if "startAtOperationTime" in positions else 50865
            doc = {"ok": 0.0, "code": code, "errmsg": "conflict"}
            error = {"events": [], "success": True, "message": "invalid", "domain": "server",
                     "code": code, "hasError": True, "reply": doc}
            for invalid in ({"domain": "command"}, {"reply": {}}, {"code": 8}):
                with self.assertRaises(Violation):
                    check(after[0].expect, {**error, **invalid}, env)
            check(after[0].expect, error, env)
            check(after[-1].expect, error, env)
            with self.assertRaises(Violation):
                check(after[-1].expect, {**error, "reply": {**doc, "errmsg": "changed"}}, env)
        self.assertTrue(all(group == expected for group in seen.values()))

    def test_conflict_inputs_are_restricted_to_the_registered_options(self):
        for pair in (("startAfter",), ("startAfter", "startAfter"), ("startAfter", "batchSize")):
            with self.assertRaises(Unsupported):
                stream_initial.conflict("collection", pair)
        plan = next(stream_initial.conflicts())
        altered = tuple(replace(step, request={**step.request, "opts": {"startAfter": {"copied": 1}}})
                        if stream_initial.FORWARD in step.rules else step for step in plan.steps)
        with self.assertRaises(ValueError):
            driver.live_watch_constraint(None, 22051, replace(plan, steps=altered), {})

    def test_each_continuation_uses_the_exact_bson_comment_or_omits_it(self):
        plans = list(stream_comments.histories())
        self.assertEqual(len({p.name for p in plans}), 66)
        for plan in plans:
            watch, *more = [s for s in plan.steps if s.command in ("aggregate", "getMore")]
            self.assertEqual([s.command for s in more], ["getMore", "getMore"])
            opts = watch.request["opts"]
            for call in (watch, *more):
                event, = call.expect.fields["events"]
                command = event["command"]
                if call is watch:
                    self.assertNotIn("comment", command.fields["pipeline"][0]["$changeStream"])
                else:
                    self.assertNotIn("opts", call.request)
                if "comment" in opts:
                    self.assertTrue(same_pattern(command.fields["comment"], opts["comment"]))
                    if type(opts["comment"]) is int:
                        with self.assertRaises(Violation):
                            check(command.fields["comment"], Long(opts["comment"]), {})
                else:
                    self.assertNotIn("comment", command.fields)
                    self.assertIn("comment", command.absent)
