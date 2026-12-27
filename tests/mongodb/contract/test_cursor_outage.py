from dataclasses import replace
import unittest

import contract
import run
from mongo80 import cursor_outage as model, outage, owners, partitions
from mongo80.terms import Long, Violation, check, resolve


LOCAL = [-7, -1, 20, 21, 35]
REMOTE = [0, 1, 4, 10, 11, 19]
ALL = sorted(LOCAL + REMOTE)


def response(step, ids, *, cid=0, partial=None):
    field = "firstBatch" if step.command == "find" else "nextBatch"
    cursor = {"ns": step.request["$db"] + ".items", "id": Long(cid), field: [partitions.row(k) for k in ids]}
    if partial is not None:
        cursor["partialResultsReturned"] = partial
    return {"ok": 1.0, "cursor": cursor}


class InterruptedCursor(unittest.TestCase):
    def test_partial_marker_required_inside_the_cursor_through_exhaustion(self):
        for n in (1, 2):
            plan = model.earlier(size=n)
            initial, middle, final = [s for s in plan.steps if model.PARTIAL in s.rules]
            self.assertIs(type(initial), outage.StopData)
            env = {}
            for step, keys, cursor_id in ((initial, LOCAL[:n], 37), (middle, LOCAL[n:n+2], 58),
                                          (final, LOCAL[n+2:], 0)):
                if step.command == "getMore":
                    self.assertNotIn("allowPartialResults", step.request)
                    self.assertEqual(resolve(step.request, env)["getMore"], Long(37 if step is middle else 58))
                for flag in (False, None, 1):
                    bad = response(step, keys, cid=cursor_id, partial=flag)
                    bad["partialResultsReturned"] = True
                    with self.assertRaises(Violation):
                        check(step.expect, bad, env.copy())
                for bad_keys in (keys[:-1], keys + [0], keys + keys):
                    with self.assertRaises(Violation):
                        check(step.expect, response(step, bad_keys, cid=cursor_id, partial=True), env.copy())
                check(step.expect, response(step, keys, cid=cursor_id, partial=True), env)
            local = plan.steps[-1]
            check(local.expect, response(local, [20]), {})
            with self.assertRaises(Violation):
                check(local.expect, response(local, [20], partial=True), {})

    def test_policy_belongs_to_find_and_never_retroactively_marks_the_first_batch(self):
        for size in (0, 1):
            for policy in (None, False, True):
                plan = model.later(size=size, allow=policy)
                start, = [s for s in plan.steps if model.OPEN in s.rules]
                end, = [s for s in plan.steps if type(s) is outage.StopData]
                self.assertIs(start.request.get("allowPartialResults"), policy)
                self.assertNotIn("allowPartialResults", end.request)
                env = {}
                check(start.expect, response(start, ALL[:size], cid=900), env)
                self.assertEqual(resolve(end.request, env)["getMore"], Long(900))
                with self.assertRaises(Violation):
                    check(start.expect, response(start, ALL[:size], cid=900, partial=True), {})
                check(end.expect, response(end, ALL[size:]), env)
                rejection = {"ok": 0.0, "code": 6, "errmsg": "unavailable"}
                if policy:
                    with self.assertRaises(Violation):
                        check(end.expect, rejection, env)
                else:
                    check(end.expect, rejection, env)
                for n in range(len(REMOTE)):
                    keys = sorted(LOCAL[size:] + REMOTE[:n])
                    partial = response(end, keys, partial=True)
                    if policy:
                        check(end.expect, partial, env)
                    else:
                        with self.assertRaises(Violation):
                            check(end.expect, partial, env)
                    with self.assertRaises(Violation):
                        check(end.expect, response(end, keys), env)
                for bad in (ALL[size:], LOCAL[size:-1], sorted(LOCAL[size:] + REMOTE[1:]),
                            LOCAL[size:] + [35], LOCAL[size:][::-1]):
                    with self.assertRaises(Violation):
                        check(end.expect, response(end, bad, partial=True), env)

    def test_stop_only_after_flush_and_restore_before_a_new_query(self):
        self.assertEqual(len(list(run.deployments(run.selected(model.SUITE, None)))), 9)
        for plan in (*model.histories(), model.recovery()):
            i, = [i for i, s in enumerate(plan.steps) if type(s) is outage.StopData]
            self.assertIs(type(plan.steps[i-1]), owners.DataStep)
            self.assertEqual(plan.steps[i-1].command, "fsync")
            bad = replace(plan, steps=plan.steps[:i-1] + plan.steps[i:])
            with self.assertRaisesRegex(ValueError, "two-shard"):
                contract.validate([bad], contract.rulebook())
        plan = model.recovery()
        i, = [i for i, s in enumerate(plan.steps) if type(s) is outage.RestoreData]
        healthy = plan.steps[i+1]
        check(healthy.expect, response(healthy, ALL), {})
        for bad in (response(healthy, ALL, partial=True), response(healthy, LOCAL)):
            with self.assertRaises(Violation):
                check(healthy.expect, bad, {})
