"""Prove that retry-clock interpretations are disjoint for an advancing failure."""

from copy import deepcopy
from dataclasses import replace
import unittest

import run
from mongo80 import retry_clocks as clocks, server_faults, server_retry_clocks as model
from mongo80.terms import Binary, Long, Unsupported, Violation, check


def observation(mode, level, *, retain):
    sid = Binary(bytes.fromhex("00112233445546778899aabbccddeeff"), 4)
    events, log = [], []
    for i in range(2):
        command = {"find": "c", "filter": {"_id": 1}, "lsid": {"id": sid},
                   "$clusterTime": clocks.cluster(12 if i and not retain else 10)}
        concern = {"level": "majority"} if level else {}
        if i and mode == "causal" and not retain:
            concern["afterClusterTime"] = clocks.time(11)
        if concern:
            command["readConcern"] = concern
        events.append({"database": "contract", "name": "find", "command": command})
        base = {"commandName": "find", "requestId": Long(1 + i)}
        log.append({**base, "phase": "started"})
        if not i:
            error = {"ok": 0.0, "code": 134, "errmsg": "retry", "operationTime": clocks.time(11),
                     "$clusterTime": clocks.cluster(12)}
            log.append({**base, "phase": "failed", "failure": error})
        else:
            cursor = {"ns": "contract.c", "firstBatch": [model.DOCUMENT], "id": Long(0)}
            log.append({**base, "phase": "succeeded", "reply": {"ok": 1.0, "cursor": cursor}})
    return {"events": events, "attemptEvents": log, "success": True, "rows": [model.DOCUMENT]}


class ReplicaClockTests(unittest.TestCase):
    def test_predictions_bind_each_clock_on_the_same_attempt_pair(self):
        self.assertEqual(len(model.CASES), 6)
        for mode, level in model.CASES:
            for retain in (False, True):
                expect = model.prediction("c", mode, level, retain=retain)
                value = observation(mode, level, retain=retain)
                check(expect, value, {})
                with self.assertRaises(Violation):
                    check(expect, observation(mode, level, retain=not retain), {})
                unchanged = deepcopy(value)
                unchanged["attemptEvents"][1]["failure"]["$clusterTime"] = clocks.cluster(10)
                duplicate = deepcopy(value)
                for event in duplicate["attemptEvents"][2:]:
                    event["requestId"] = Long(1)
                missing = deepcopy(value)
                missing["events"][1]["command"].pop("lsid")
                for wrong in (unchanged, duplicate, missing, {**value, "rows": []}):
                    with self.assertRaises(Violation):
                        check(expect, wrong, {})

    def test_causal_operation_and_signed_gossip_are_exact(self):
        expect = model.prediction("c", "causal", True, retain=False)
        for edit in ({"operationTime": clocks.time(12)}, {"$clusterTime": clocks.cluster(13)}):
            value = observation("causal", True, retain=False)
            value["attemptEvents"][1]["failure"].update(edit)
            with self.assertRaises(Violation):
                check(expect, value, {})
        value = observation("causal", True, retain=False)
        value["events"][1]["command"]["$clusterTime"]["signature"]["keyId"] = Long(8)
        with self.assertRaises(Violation):
            check(expect, value, {})

    def test_independent_control_and_cleanup(self):
        for plan in model.histories():
            index, = (n for n, step in enumerate(plan.steps, 1) if model.PUBLIC in step.rules)
            primary = plan.steps[index - 1]
            self.assertEqual(primary.review.rule, model.RETAIN)
            self.assertNotIn("clientSlot", primary.request)
            self.assertEqual(plan.steps[2].request["clientSlot"], 1)
            for i, value in ((index - 2, model.POINT), (index, server_faults.OFF)):
                self.assertEqual(plan.steps[i].request["command"], value)
                self.assertEqual(plan.steps[i].request["clientSlot"], 1)
            for n in range(len(plan.steps) + 1):
                self.assertEqual(run.independent_tail(plan, n), n == index)
            self.assertFalse(run.independent_tail(replace(plan, retry_reads=False), index))
            self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[:-1]), index))
        for args in (("causal", 1), ("unknown", True)):
            with self.assertRaises(Unsupported):
                model.history(*args)
