from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import published_runner_watches as audit
from mongo80 import runner_watches as model
from mongo80.terms import Kind, Ref


class RunnerWatches(unittest.TestCase):
    def test_distinct_namespaces_and_event_order(self):
        plan, offsets = model.program(0)
        coll = plan.steps[0].request["collection"]
        seed = [(s.request.get("database", "contract"), s.request["collection"])
                for s in plan.steps[:offsets[0]] if s.command == "create"]
        self.assertEqual(seed, [("contract", coll), ("contract", coll + "_other"), ("contract_other", coll)])
        writes = [plan.steps[i] for i in offsets[1:4]]
        changes = [plan.steps[i].expect.fields["event"].fields for i in offsets[4:]]
        self.assertEqual([tuple(change["ns"][k] for k in ("db", "coll")) for change in changes], seed[1:] + seed[:1])
        for call, event in zip(writes, changes, strict=True):
            self.assertEqual(call.request["clientSlot"], 1)
            self.assertEqual(event["fullDocument"]["_id"], call.expect.fields["reply"].fields["insertedId"])
            self.assertEqual(event["documentKey"], {"_id": event["fullDocument"]["_id"]})

    def test_stale_resume_position_rejected_by_the_source_audit(self):
        plan, offsets = model.program(1)
        opening, last = plan.steps[offsets[0]], plan.steps[offsets[-1]]
        expected, = audit.starts(opening, last, opening.request["collection"], True)
        self.assertEqual(len(expected["events"]), 3)
        self.assertEqual(last.expect.fields["watchApplied"], ["close", "close"])
        changed = deepcopy(last)
        first, second = changed.expect.fields["reopens"]
        token = opening.expect.fields["batches"][0]["postBatchResumeToken"]
        stage = second["events"][-1]["command"].fields["pipeline"][0]["$changeStream"]
        self.assertEqual(stage["resumeAfter"], Ref(first["batch"]["postBatchResumeToken"].name, Kind.TOKEN))
        stage["resumeAfter"] = Ref(token.name)
        with self.assertRaisesRegex(ValueError, "cached token"):
            audit.starts(opening, changed, opening.request["collection"], True)

    def test_a_namespace_cannot_be_seeded_after_the_watch_opens(self):
        plan = next(p for p in contract.watch_cases() if p.name == model.program(0)[0].name)
        changed = replace(plan, steps=(*plan.steps[:3], plan.steps[4], plan.steps[3], *plan.steps[5:]))
        with self.assertRaisesRegex(ValueError, "invalid published watch"):
            contract.validate([changed], contract.rulebook(), "client")
