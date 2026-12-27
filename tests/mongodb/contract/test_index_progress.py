from dataclasses import replace
import unittest

import contract
from mongo80 import index_progress as p
from mongo80.terms import Binary, Long, Violation, check


def batch(items):
    return {"ok": 1, "cursor": {"id": Long(0), "ns": p.NS, "firstBatch": items}}


class IndexProgress(unittest.TestCase):
    def test_live_uuid_wraps_one_index_and_is_stable_across_both_shapes(self):
        env = {}
        key = Binary(b"a" * 16, 4)
        other = Binary(b"b" * 16, 4)
        pair = [p.PRIMARY, {"spec": p.FIRST, "buildUUID": key}]
        check(p.listing(False, first=True), batch(pair[::-1]), env)
        check(p.listing(False), batch(pair), env)
        info = {"buildUUID": key, "method": "Hybrid", "opid": 42, "phase": 1,
                "phaseStr": "collection scan", "resumable": True, "replicationState": {"state": "In progress"}}
        def detailed(fields):
            return batch([{"spec": p.PRIMARY}, {"spec": p.FIRST, "indexBuildInfo": fields}])
        check(p.listing(True), detailed(info), env)
        for changes in ({"buildUUID": other}, {"method": ""}, {"resumable": False},
                        {"phase": -1}, {"replicationState": {}}):
            with self.assertRaises(Violation):
                check(p.listing(True), detailed({**info, **changes}), env)
        for details, old in ((False, batch(pair)), (True, detailed(info))):
            final = p.listing(details, ready=True)
            with self.assertRaises(Violation):
                check(final, old, env)
            docs = [p.PRIMARY, p.FIRST]
            check(final, batch([{"spec": x} for x in docs] if details else docs), env)

    def test_join_and_start_must_surround_private_loss_of_one_vote(self):
        h = p.history()
        work = [s for s in h.steps if s.member_event]
        self.assertEqual([(s.member_event, s.request["returnOnStart"]) for s in work],
                         [("stop-left", True), ("restart-left", False)])
        wrong = replace(work[0], request={**work[0].request, "returnOnStart": 1})
        altered = replace(h, steps=tuple(wrong if s is work[0] else s for s in h.steps))
        with self.assertRaisesRegex(ValueError, "three-voter schedule"):
            contract.validate([altered], contract.rulebook())
