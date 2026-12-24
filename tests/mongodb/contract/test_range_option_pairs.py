"""Check identity, range preservation and exact cuts in both command paths."""

from dataclasses import replace
import unittest

import driver
import ledger
import option_evidence
import run
from mongo80 import range_option_pairs as cases, stable_client
from mongo80.terms import Long, Violation, check


def first(step):
    return step.expect.fields["cursor"].fields["firstBatch"]


class RangeOptionTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = {p.name.removeprefix("range_type_"): p for p in cases.histories(driver=False)}
        plans = stable_client.ordinary(cases.histories(driver=True))
        cls.client = {p.name.removeprefix("driver-range_type_"): p for p in plans}

    def test_pairs_and_independent_observations(self):
        plans = list(self.raw.values())
        _, manual = ledger.options(plans)
        evidence = option_evidence.planned({k: manual[k] for k in cases.SCOPE}, plans)
        self.assertEqual(evidence["totals"]["typePair"]["planned"], 11)
        self.assertEqual({r["path"] for r in evidence["options"] if "valuePair" in r}, {"min", "max", "shard"})
        for key, plan in self.raw.items():
            client = self.client[key]
            for i, (step, call) in enumerate(zip(plan.steps, client.steps, strict=True), 1):
                if "option.partition" in step.rules:
                    self.assertEqual(call.command, "aggregate")
                    join = call.request["command"]["pipeline"][1]["$lookup"]
                    self.assertEqual((join["from"], join["localField"], join["foreignField"]),
                                     ("chunks", "uuid", "uuid"))
                    rows = call.expect.fields["reply"].fields["cursor"].fields["firstBatch"]
                    self.assertEqual(rows, [{**row, "uuid": cases.shard_fields.CURRENT} for row in first(step)])
                else:
                    self.assertEqual(step.command, call.command)
                if step.invalid_type:
                    self.assertFalse(call.expect.fields["success"])
                    self.assertTrue(run.independent_tail(plan, i))
                    self.assertTrue(run.independent_tail(client, i))
                    self.assertIn(plan.steps[i].command, ("find", "listShards"))
                    altered = replace(plan, steps=plan.steps[:-1])
                    self.assertFalse(run.independent_tail(altered, i))
                elif step.command == "find":
                    self.assertFalse(run.independent_tail(plan, i))

    def test_zone_document_after_each_rejected_reassignment(self):
        h = self.raw["zones"]
        reads = [first(s) for s in h.steps if "option.zone_rows" in s.rules]
        row = {"ns": h.steps[1].request["shardCollection"], "tag": "East",
               "min": {"code": 0}, "max": {"code": 10}}
        self.assertEqual(reads, [[]] * 3 + [[row]] * 5 + [[]])
        self.assertEqual([s.expect.fields["code"] for s in h.steps if "option.zone_conflict" in s.rules],
                         [178, 9, 9, 9])
        for field, value in (("ns", "unknown"), ("tag", "West"), ("min", row["max"]), ("max", row["min"])):
            with self.assertRaises(Violation):
                check(reads[3], [{**row, field: value}], {})

    def test_partitions_compare_both_ends_and_absence_of_jumbo(self):
        for selector in cases.SCOPE["split"]:
            steps = self.raw[selector].steps
            partitions = [s for s in steps if "option.partition" in s.rules]
            self.assertEqual(partitions[-1], cases.partition())
            self.assertTrue(all(s == cases.partition() for s in partitions[:-2]))
            a, b = first(partitions[-2])
            self.assertEqual(a["min"], cases.LOW)
            self.assertEqual(b["max"], cases.HIGH)
            self.assertEqual(a["max"], b["min"])
            cut = a["max"]["code"]
            if selector == "bounds":
                self.assertIs(type(cut), Long)
                self.assertEqual(cut, sorted(map(cases.hash_values.key, (0, -1, 1, 42, -(2**31))))[2])
            else:
                self.assertEqual(cut, 4 if selector == "middle" else 1)
            actual = [{k: v for k, v in row.items() if k != "jumbo"} for row in (a, b)]
            check([a, b], actual, {})
            for bad in ({"jumbo": True}, {"shard": "other"}, {"max": cases.HIGH}):
                with self.assertRaises(Violation):
                    check([a, b], [{**actual[0], **bad}, actual[1]], {})
        requests = [s for s in self.raw["single"].steps if s.command == "mergeAllChunksOnShard"]
        self.assertEqual(requests[-1].request["maxNumberOfChunksToMerge"], 3)
        self.assertEqual([s.invalid_type for s in requests[:-2]], ["shard", "maxNumberOfChunksToMerge"])
        empty, control = requests[-2:]
        self.assertIn("migration.shard_name", empty.rules)
        self.assertEqual(empty.request, {**control.request, "shard": ""})

    def test_entire_batch_is_encodable_before_the_first_server_response(self):
        for plan in self.client.values():
            self.assertEqual(len(list(driver.inputs(plan))), len(plan.steps))

    def test_decoder_maps_missing_zero_and_protocol_error_codes(self):
        call, = [s for s in self.client["middle"].steps if "client.split_type" in s.rules]
        result = replace(call.expect, fields={k: v for k, v in call.expect.fields.items() if k != "events"})
        for server, reported in ((None, 17), (0, 17), (17, 59), (14, 14)):
            reply = {"ok": 0.0, "errmsg": "selector"}
            if server is not None:
                reply.update(code=server)
            error = {"domain": "server", "code": reported, "message": "selector"}
            actual = {"success": False, "reply": reply, "error": error}
            check(result, actual, {})
            with self.assertRaises(Violation):
                check(result, {**actual, "error": {**error, "code": reported + 1}}, {})
            with self.assertRaises(Violation):
                check(call.review.expect, actual, {})
            if server:
                check(call.review.expect, {**actual, "reply": {**reply, "codeName": "error"}}, {})
        for bad in ({"ok": 1}, {"code": -1}, {"code": True}, {"code": 14.0}, {"errmsg": ""}):
            with self.assertRaises(Violation):
                check(result, {**actual, "reply": {**reply, **bad}}, {})
