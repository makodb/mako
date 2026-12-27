import unittest
from dataclasses import replace

import contract
from mongo80 import replica, routed_restart as routed
from mongo80.terms import Bind, Long, Ref, Unsupported, Violation, check


def tagged(plan, rule):
    return [step for step in plan.steps if rule in step.rules]


def event(step):
    return step.expect.fields["cursor"].fields["nextBatch"][0].fields


class RoutedRestartTests(unittest.TestCase):
    def test_missing_collection_and_filter_have_distinct_positions(self):
        plans = contract.compile_plans(routed.SUITE)
        self.assertEqual(len(plans), 12)
        self.assertEqual([p.profile for p in plans], [replica.ROUTER] * 4 + [replica.SHARDS] * 8)
        for plan in plans[:4]:
            self.assertEqual([s.command for s in plan.steps[:2]], ["enableSharding", "aggregate"])
            first, *restarts = tagged(plan, "rwatch.open")
            self.assertEqual(first.request["pipeline"][1:],
                             [{"$match": {"operationType": "invalidate"}}] if len(restarts) == 1 else [])
            stops = tagged(plan, "stream.invalidate")
            self.assertEqual(len(stops), len(restarts))
            for stop, restart, closed in zip(stops, restarts, tagged(plan, "rwatch.closed"), strict=True):
                token = event(stop)["_id"]
                self.assertTrue(token.fresh)
                self.assertEqual(restart.request["pipeline"], [{"$changeStream": {"startAfter": Ref(token.name)}}])
                self.assertEqual(stop.request["getMore"], closed.request["getMore"])
            self.assertEqual(len({event(s)["_id"].name for s in stops}), len(stops))
            self.assertEqual(len(tagged(plan, "stream.dead")), len(stops))
            insert, = tagged(plan, "stream.insert")
            self.assertEqual(event(insert)["fullDocument"], {"_id": 2, "generation": len(stops) + 1})
            self.assertEqual(len(tagged(plan, "stream.empty")), 2)

    def test_the_next_batch_must_close_exactly_the_delivered_cursor(self):
        for size in 1, 2:
            plan = routed.missing(False, size)
            last, = tagged(plan, "rwatch.last")
            done, = tagged(plan, "rwatch.closed")
            dead, = tagged(plan, "stream.dead")
            self.assertEqual(last.request["batchSize"], size)
            self.assertEqual(done.request, dead.request)
            handle = last.request["getMore"]
            live = Long(501)
            cursor = last.expect.fields["cursor"].fields
            ns = cursor["ns"]
            closed = {"ok": 1, "cursor": {"ns": ns, "id": Long(0), "nextBatch": [],
                                          "postBatchResumeToken": {"_data": "end"}}}
            stale = {"ok": 0, "code": 43, "errmsg": "closed"}
            env = {handle.name: live}
            for bad in (Long(502), 0, 501):
                with self.assertRaises(Violation):
                    check(cursor["id"], bad, env)
            if size == 1:
                with self.assertRaises(Violation):
                    check(cursor["id"], Long(0), env)
            for actual in (live, Long(0)) if size == 2 else (live,):
                trial = dict(env)
                check(cursor["id"], actual, trial)
                accepted, rejected = (closed, stale) if actual == live else (stale, closed)
                for wrong in (rejected, {"ok": 1, "cursor": dict(closed["cursor"], id=live)},
                              {"ok": 1, "cursor": dict(closed["cursor"], nextBatch=[{"operationType": "insert"}])},
                              {"ok": 0, "code": 2, "errmsg": "wrong"}):
                    with self.assertRaises(Violation):
                        check(done.expect, wrong, trial)
                check(done.expect, accepted, trial)
                check(dead.expect, stale, trial)
                with self.assertRaises(Violation):
                    check(dead.expect, closed, trial)

    def test_replay_is_exclusive_and_reuses_event_identity(self):
        for plan in routed.paired():
            first, second, repeat = tagged(plan, "stream.insert")
            initial, restart = tagged(plan, "rwatch.open")
            self.assertEqual(initial.request.get("collation"), restart.request.get("collation"))
            self.assertEqual(restart.request["pipeline"],
                             [{"$changeStream": {"resumeAfter": Ref(event(first)["_id"].name)}}])
            self.assertLess(plan.steps.index(first), next(i for i, s in enumerate(plan.steps) if s.command == "drop"))
            self.assertLess(next(i for i, s in enumerate(plan.steps) if s.command == "drop"), plan.steps.index(second))
            replay = tagged(plan, "rwatch.replay")
            self.assertEqual(replay[0], repeat)
            self.assertEqual([event(s)["operationType"] for s in replay], ["insert", "drop", "invalidate"])
            originals = second, tagged(plan, "stream.drop")[0], tagged(plan, "stream.invalidate")[0]
            for new, old in zip(replay, originals, strict=True):
                for key in "_id", "clusterTime":
                    self.assertIsInstance(event(old)[key], Bind)
                    self.assertEqual(event(new)[key], Ref(event(old)[key].name))
            self.assertEqual(plan.steps[-1].expect.fields["cursor"].fields["firstBatch"], [])

    def test_shard_key_is_not_reconstructed_from_latest_catalog(self):
        for plan in routed.paired():
            field, = tagged(plan, "rwatch.shard")[0].request["key"]
            for step, key in zip(tagged(plan, "rwatch.key"), (3, 13, 13), strict=True):
                doc = {"_id": key, "side": key - 1}
                expected = event(step)["documentKey"]
                check(expected, {field: doc[field], "_id": key}, {})
                for wrong in ({}, {"side": doc["side"]}, {"_id": key, "side": key},
                              {"_id": key} if field == "side" else doc):
                    with self.assertRaises(Violation):
                        check(expected, wrong, {})

    def test_the_entire_routed_history_is_bound(self):
        for plan in (routed.missing(False), routed.across("side", True)):
            steps = list(plan.steps)
            i = steps.index(tagged(plan, "rwatch.open")[-1])
            steps[i] = replace(steps[i], request={**steps[i].request, "pipeline": [{"$changeStream": {}}]})
            for altered in (replace(plan, profile="replica"), replace(plan, name="foreign"),
                            replace(plan, steps=tuple(steps)), replace(plan, steps=plan.steps[1:])):
                with self.assertRaisesRegex(ValueError, "routed stream restart"):
                    contract.validate([altered], contract.rulebook())
        with self.assertRaises(Unsupported):
            routed.across("other", True)
