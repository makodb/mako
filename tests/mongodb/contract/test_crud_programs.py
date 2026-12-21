from collections import Counter
from dataclasses import replace
import unittest

import contract
import sources
import unified
from mongo80 import crud_programs
from mongo80.terms import Unsupported, Violation, check


class CrudPrograms(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inputs = sources.rows("crud_programs")
        cls.plans = contract.compile_plans("crud-programs")
        cls.rows = [r for r in sources.rows("unified") if r["suite"].startswith("crud/unified/")]

    def test_every_candidate_has_a_distinct_history(self):
        candidates = [r for r in self.rows if r["gate"] == "candidate"]
        self.assertEqual(len(candidates), 238)
        self.assertEqual(len(set(r["history"] for r in candidates)), len(candidates))
        self.assertTrue(all(r.get("checked") for r in candidates))
        self.assertFalse(any("history" in r for r in self.rows if r["gate"] != "candidate"))
        index = {(r["suite"], r["testIndex"]): r["history"] for r in candidates}
        self.assertEqual(len(self.plans), 109)
        for item, plan in zip(self.inputs, self.plans, strict=True):
            self.assertEqual(index["crud/unified/" + item["suite"] + ".json", item["testIndex"]], plan.name)
            self.assertEqual(plan.profile, item["profile"])

    def test_reject_unbound_and_inapplicable_links(self):
        row = {"history": "a", "checked": ["result"], "ordinary": ["single"], "gate": "candidate"}
        unified.validate_links([row], {"a": "standalone"}, set())
        unified.validate_links([row], {}, {"a"})
        for deployed, peers in (({}, set()), ({"a": "standalone"}, {"a"}), ({"a": "replica"}, set())):
            with self.assertRaises(ValueError):
                unified.validate_links([row], deployed, peers)
        for change in ({"checked": []}, {"gate": "skip"}):
            with self.assertRaises(ValueError):
                unified.validate_links([{**row, **change}], {"a": "standalone"}, set())

    def test_only_inputs_enter_the_contract(self):
        item = self.inputs[0]
        for change in ({"outcome": []}, {"testIndex": -1}, {"suite": "../input"},
                       {"steps": [{**item["steps"][0], "expectResult": None}]}):
            with self.assertRaises(Unsupported):
                crud_programs.published({**item, **change})

    def test_distinct_databases_preserved_through_readback(self):
        name = "driver-crud_client-bulkWrite-mixed-namespaces_0"
        plan, = (p for p in self.plans if p.name == name)
        self.assertEqual([s.command for s in plan.steps],
                         ["create", "insert", "insert", "bulkWrite", "find", "find", "find"])
        reads = plan.steps[-3:]
        self.assertEqual([s.expect.fields["events"][0]["database"] for s in reads],
                         ["contract", "contract", "contract_1"])
        self.assertEqual([s.expect.fields["rows"] for s in reads], [
            [{"_id": 1}, {"_id": 2}], [{"_id": 1, "x": 12}], [{"_id": 4, "x": 45}]])
        self.assertEqual(reads[-1].request["database"], "contract_1")

    def test_success_observation_is_independent_of_the_return_value(self):
        writes = [(p, s) for p in self.plans for s in p.steps if s.request.get("observeWriteResult")]
        self.assertEqual(Counter(s.command for _, s in writes), {"bulkWrite": 2, "update": 2})
        for p, s in writes:
            expected = s.expect.fields["succeeded"]
            reply = {k: n.value for k, n in expected[0]["reply"].fields.items()}
            counter = "n" if s.command == "update" else "nMatched"
            self.assertEqual(reply[counter], 1)
            check(expected, [{"name": s.command, "reply": reply}], {})
            with self.assertRaises(Violation):
                check(expected, [], {})
            with self.assertRaises(Violation):
                check(expected, [{"name": s.command, "reply": {**reply, counter: 0}}], {})
            bad = replace(s, request={**s.request, "observeWriteResult": False})
            with self.assertRaisesRegex(ValueError, "sorted write reply"):
                contract.validate([replace(p, steps=tuple(bad if t is s else t for t in p.steps))],
                                  contract.rulebook(), "client")
