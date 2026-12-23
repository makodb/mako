from dataclasses import replace
import unittest

import contract
from declaration_coverage import mention
import manual_results
from mongo80 import result_cases as cases
from mongo80.terms import Binary, Contains, Elements, Kind, Long, Step, Timestamp, Violation, check, fail, ok


class ResultFields(unittest.TestCase):
    def test_nonempty_queues_must_share_a_resource(self):
        plan = cases.queues()
        op = next(s for s in plan.steps if s.command == "currentOp")
        self.assertIs(op.request["waitingForLock"], True)
        i = next(i for i, s in enumerate(plan.steps) if s.start_before)
        self.assertIs(plan.steps[i - plan.steps[i].start_before], op)
        probe = next(s for s in plan.steps if s.command == "lockInfo")
        lock = {"mode": "IX", "enqueueAtFront": False, "compatibleFirst": True,
                "debugInfo": "", "clientInfo": {}}
        row = {"resourceId": "global", "granted": [{**lock, "mode": "S"}], "pending": [lock]}
        check(probe.expect, {"ok": 1, "lockInfo": [row]}, {})
        for rows in ([], [{**row, "pending": []}, {**row, "granted": []}],
                     [{**row, "pending": [{**lock, "mode": "Z"}]}]):
            with self.assertRaises(Violation):
                check(probe.expect, {"ok": 1, "lockInfo": rows}, {})
        altered = replace(op, request={**op.request, "waitingForLock": False})
        with self.assertRaisesRegex(ValueError, "interruption"):
            contract.validate([replace(plan, steps=tuple(altered if s is op else s for s in plan.steps))],
                              contract.rulebook())

    def test_each_clock_has_its_own_floor(self):
        seed, response = cases.clocks().steps
        env = {}
        check(seed.expect, {"ok": 1, "n": 1, "operationTime": Timestamp(7)}, env)
        clocks = {k: v for k, v in response.expect.fields.items() if k in ("operationTime", "$clusterTime")}
        pattern = Contains(clocks)
        signature = {"keyId": Long(12), "hash": Binary(bytes(20))}
        cluster = {"clusterTime": Timestamp(10), "signature": signature}
        result = {"operationTime": Timestamp(7), "$clusterTime": cluster}
        check(pattern, result, env)
        for update in ({"operationTime": Timestamp(6)}, {"operationTime": Long(11)},
                       {"$clusterTime": {**cluster, "clusterTime": Timestamp(6)}},
                       {"$clusterTime": {**cluster, "signature": {**signature, "keyId": 12}}}):
            with self.assertRaises(Violation):
                check(pattern, {**result, **update}, env)

    def test_after_wait_for_delete_orphans_is_required_and_int64(self):
        plan = cases.analysis()
        moves = [s for s in plan.steps if s.command == "moveChunk"]
        self.assertTrue(moves[-1].request["_waitForDelete"])
        step = next(s for s in plan.steps if s.command == "analyzeShardKey")
        field = step.expect.fields["keyCharacteristics"].fields["numOrphanDocs"]
        check(field, Long(0), {})
        for bad in (None, 0, Long(1)):
            with self.assertRaises(Violation):
                check(field, bad, {})

    def test_details_are_specific_to_the_requested_defragmentation(self):
        plan = cases.defragment()
        self.assertEqual([s.request["defragmentCollection"] for s in plan.steps
                          if s.command == "configureCollectionBalancing"], [True, False])
        step = next(s for s in plan.steps if s.command == "balancerCollectionStatus")
        header = {"ok": 1, "balancerCompliant": False, "chunkSize": 2,
                  "firstComplianceViolation": "defragmentingChunks"}
        progress = {"currentPhase": "moveAndMergeChunks", "progress": {"remainingChunksToProcess": 1}}
        check(step.expect, {**header, "details": progress}, {})
        for bad in ({}, {"details": []}, {"details": {"progress": {"remainingChunksToProcess": -1}}},
                    {"details": progress, "firstComplianceViolation": "draining"}):
            with self.assertRaises(Violation):
                check(step.expect, {**header, **bad}, {})

    def test_local_data_blocks_cleanup_even_after_range_deletions(self):
        plan = cases.occupied()
        i = next(i for i, s in enumerate(plan.steps) if "reply.occupied" in s.rules and s.command == "insert")
        local, present, routed, blocked, listing, again, erase, cleared = plan.steps[i:i + 8]
        self.assertTrue(all(s.on_member for s in (local, present, again, erase, cleared)))
        self.assertFalse(routed.on_member)
        self.assertEqual(local.request["documents"], [erase.request["deletes"][0]["q"]])
        self.assertEqual(present.request, routed.request)
        self.assertEqual(routed.expect, cleared.expect)
        self.assertEqual(listing.command, "listShards")
        ns = local.request["$db"] + "." + local.request["insert"]
        fields = {"ok": 1, "state": "pendingDataCleanup", "pendingRangeDeletions": 0,
                  "msg": "waiting for data to be cleaned up", "firstNonEmptyCollection": ns}
        check(blocked.expect, fields, {})
        for bad in ({"state": "completed"}, {"pendingRangeDeletions": 1}, {"firstNonEmptyCollection": ns + "1"}):
            with self.assertRaises(Violation):
                check(blocked.expect, {**fields, **bad}, {})


class ResultBindingTests(unittest.TestCase):
    def test_top_counts_only_actual_namespace_keys(self):
        path = ("totals", "{namespace}", "queries")
        for bad in ("queries", "note", ".test", "db."):
            self.assertIsNone(mention(ok(totals={bad: {"queries": {}}}), path))
        self.assertIsNone(mention(ok(totals={"test.c": {"total": {}}}), path))
        self.assertEqual(mention(ok(totals={"db.c.x": {"queries": {}}}), path), "required")

    def test_pending_other_and_empty_array_are_not_required(self):
        def status(pattern, pending=None):
            step = Step((), {"test": 1}, pattern, pending=pending)
            return manual_results.inspect("test", "rows[].k", [(step, {"step": 1})], mention)["status"]
        row = Contains({"k": Kind.INTEGER})
        self.assertEqual(status(ok(rows=Elements(row))), "conditional")
        self.assertEqual(status(ok(rows=Elements(row, minimum=1))), "required")
        self.assertEqual(status(ok(rows=[])), "unmentioned")
        self.assertEqual(status(ok(), ok(rows=[row])), "pending")
        self.assertEqual(status(Contains({"ok": fail(20).fields["ok"], "rows": [row]})), "other")
