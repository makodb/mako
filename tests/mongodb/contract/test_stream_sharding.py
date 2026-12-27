"""Key shape, resume position, range placement and router identity."""

from dataclasses import replace
import unittest

import contract
import run
from mongo80 import owners, replica, routed_txn, stream_sharding as watch, transfer_handoff
from mongo80.terms import Bind, Long, Ref, Step, Unsupported, Violation, check


def marked(plan, rule):
    return [s for s in plan.steps if rule in s.rules]


def event(step):
    return step.expect.fields["cursor"].fields["nextBatch"][0]


class ShardingStreamTests(unittest.TestCase):
    def test_bare_key_and_pre_sharding_resume_positions(self):
        for scope in ("collection", "database"):
            for at_time in (False, True):
                p = watch.changed_key(scope, at_time=at_time)
                first, second = marked(p, "shardwatch.filtered")
                for opening in first, second:
                    self.assertEqual(opening.request["aggregate"], p.name if scope == "collection" else 1)
                    self.assertEqual(opening.request["pipeline"][1:], [{"$match": {"ns.coll": p.name}}])
                option = {"startAtOperationTime": Ref("time0")} if at_time else {"resumeAfter": Ref("event0")}
                self.assertEqual(second.request["pipeline"][0], {"$changeStream": option})
                original = [{"_id": 1}, {"x": 6, "_id": 2}, {"x": 13, "_id": 3}]
                seen = [event(s).fields for s in marked(p, "stream.await")]
                self.assertEqual([s["documentKey"] for s in seen], original + original[int(not at_time):])
                self.assertTrue(all(type(s["_id"]) is Bind for s in seen[:3]))
                self.assertEqual(len(marked(p, "shardwatch.replay")), len(seen) - 3)
                for i, row in enumerate(seen[3:], int(not at_time)):
                    self.assertEqual(row["_id"], Ref("event" + str(i)))
                    self.assertEqual(row["clusterTime"], Ref("time" + str(i)))
                    self.assertEqual(row["fullDocument"], seen[i]["fullDocument"])
                check(seen[1]["documentKey"], {"_id": 2, "x": 6}, {})
                for key in ({"_id": 2}, {"y": 6, "_id": 2}, {"_id": 2, "x": Long(6)}, {"x": 13, "_id": 2}):
                    with self.assertRaises(Violation):
                        check(seen[1]["documentKey"], key, {})

    def test_updates_second_owner_and_exact_lower_boundary(self):
        for scope in ("collection", "database"):
            for at_time in (False, True):
                p = watch.updated_key(scope, at_time=at_time)
                updates = marked(p, "stream.update")
                self.assertEqual(len(updates), 3 + at_time)
                for i, s in enumerate(updates):
                    key = 1 if i == 0 or (at_time and i == 2) else 2
                    delta, full = event(s).choices
                    for alternative in (delta, full):
                        self.assertEqual(alternative.fields["documentKey"], {"x": 3 if key == 1 else 13, "_id": key})
                    self.assertEqual(delta.fields["updateDescription"].fields["updatedFields"], {"changed": key})
                    self.assertEqual(full.fields["fullDocument"]["changed"], key)
                self.assertEqual([event(s).fields["documentKey"] for s in marked(p, "stream.insert")],
                                 [{"x": 5, "_id": 3}, {"x": 10, "_id": 4}])
                residents = marked(p, "partition.resident")
                self.assertEqual([type(s) for s in residents], [Step, owners.DataStep] * 2)
                self.assertEqual([[d["_id"] for d in s.expect.fields["cursor"].fields["firstBatch"]]
                                  for s in residents], [[1, 3], [2, 4]] * 2)

    def test_second_router_gets_a_new_cursor_and_only_the_unread_suffix(self):
        for prime in (False, True):
            p = watch.second_router(prime)
            self.assertEqual(len(marked(p, "shardwatch.prime")), int(prime))
            hops = [s for s in p.steps if type(s) is routed_txn.SecondRouter]
            self.assertEqual([s.command for s in hops], ["find"] * prime + ["aggregate"] + ["getMore"] * 3
                             + ["killCursors"])
            second, = marked(p, "shardwatch.switch")
            self.assertEqual(second.request["pipeline"][0], {"$changeStream": {"resumeAfter": Ref("event3")}})
            self.assertEqual([event(s).fields["documentKey"] for s in marked(p, "shardwatch.suffix")],
                             [{"x": 5, "_id": 5}, {"x": 10, "_id": 6}])
            self.assertEqual([s.request["getMore"] for s in hops if s.command == "getMore"],
                             [Ref("streamCursor2")] * 3)
            self.assertEqual(hops[-1].request["cursors"], [Ref("streamCursor2")])

    def test_fresh_clusters_and_canonical_routes(self):
        plans = run.selected(watch.SUITE, None)
        groups = list(run.deployments(plans))
        self.assertEqual(len(groups), 10)
        for profile, (boot, p) in groups:
            self.assertEqual(boot.name, replica.SETUPS[profile])
            self.assertEqual(p.profile, profile)
            self.assertTrue(p.name.startswith(watch.PREFIX))
        boot, p = transfer_handoff.bootstrap(), watch.second_router(True)
        client = next(iter(contract.handoff_cases()))
        self.assertEqual([group for _, group in run.deployments([boot, p, client])], [[boot, client], [boot, p]])
        switch, = marked(p, "shardwatch.switch")
        for altered in (Step(**vars(switch)), replace(switch, request={**switch.request, "cursor": {"batchSize": Long(0)}})):
            invalid = replace(p, steps=tuple(altered if s is switch else s for s in p.steps))
            with self.assertRaisesRegex(ValueError, "handoff"):
                contract.validate([invalid], contract.rulebook())
            with self.assertRaisesRegex(ValueError, "handoff"):
                list(run.deployments([boot, invalid]))

    def test_transition_preconditions(self):
        state = watch.Watch("collection", "trial")
        for fn in (state.shard, state.move, state.finish):
            with self.assertRaises(Unsupported):
                fn()
        state.change(1, 3)
        state.shard()
        with self.assertRaises(Unsupported):
            state.shard()
        state.move()
        with self.assertRaises(Unsupported):
            state.move()
        with self.assertRaises(Unsupported):
            state.update(10)
