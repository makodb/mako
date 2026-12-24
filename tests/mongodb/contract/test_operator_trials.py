from dataclasses import replace
import unittest

import contract
from mongo80 import operator_trials as trials
from mongo80.terms import Long, Violation, check
import operator_usage
import run


def entries(plans, missed=None):
    for p in plans:
        for i, step in enumerate(p.steps, 1):
            yield step, (p.name, i) != missed, {"history": p.name, "step": i}


class ConstraintTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        plans = run.selected(trials.SUITE, None)
        cls.bson = {p.name: p for p in plans if p.name.startswith(trials.PREFIX)}
        cls.driver = {p.name.removeprefix("driver-"): p for p in plans if p.name.startswith("driver-")}

    def pair(self, suffix):
        return [rows[trials.PREFIX + suffix] for rows in (self.bson, self.driver)]

    def test_corresponding_cases_use_distinct_populations_and_one_named_failure(self):
        self.assertEqual(self.bson.keys(), self.driver.keys())
        for key, raw in self.bson.items():
            peer = self.driver[key]
            self.assertEqual(len(peer.steps), 4)
            self.assertEqual(len(raw.steps), 4)
            self.assertEqual(raw.steps[2].subject, peer.steps[2].subject)
            self.assertEqual(raw.steps[2].subject.name, key)
            self.assertNotEqual(raw.steps[0].request["insert"], peer.steps[0].request["command"]["insert"])
            self.assertEqual(raw.steps[0].request["documents"], peer.steps[0].request["command"]["documents"])
            self.assertEqual(raw.steps[-1].command, "find")
            self.assertEqual(peer.steps[-1].command, "find")
        selected = list(self.bson.values()) + list(self.driver.values())
        summary = operator_usage.audit(entries(selected))["constraints"]
        self.assertEqual(summary["roles"]["window"], {"cases": 131, "commandErrors": 131, "passedRaw": 131,
                                                       "passedC": 131, "passedBoth": 131, "forms": 32, "complete": 32})
        self.assertFalse(any(s.startswith("window ") for s in summary["withoutPair"]))
        self.assertEqual(summary["incomplete"], [])

    def test_driver_needs_both_reply_and_matching_server_error(self):
        _, peer = self.pair("window_firstN_fraction")
        step = peer.steps[2]
        event = {"name": "aggregate", "database": "contract", "command": step.request["command"]}
        for code in (5787903, 8070607, 8178107):
            reply = {"ok": 0.0, "code": code, "errmsg": "invalid n"}
            error = {"domain": "server", "code": code, "message": "invalid n"}
            good = {"events": [event], "success": False, "reply": reply, "error": error}
            check(step.expect, good, {})
            for fields in ({"events": []}, {"success": True}, {"reply": {**reply, "cursor": {}}},
                           {"reply": {**reply, "ok": 1}}, {"error": {**error, "domain": "other"}},
                           {"error": {**error, "code": 5787903 if code != 5787903 else 8178107}},
                           {"reply": {**reply, "code": 8155711}, "error": {**error, "code": 8155711}}):
                env = {}
                with self.assertRaises(Violation):
                    check(step.expect, {**good, **fields}, env)
                self.assertEqual(env, {})

    def test_rank_failure_precedence_and_types(self):
        raw, _ = self.pair("window_documentNumber_precedence")
        step = raw.steps[2]
        spec = step.request["pipeline"][0]["$setWindowFields"]
        self.assertNotIn("sortBy", spec)
        self.assertIn("window", spec["output"]["result"])
        good = {"ok": 0, "code": 5371601, "errmsg": "explicit frame"}
        check(step.expect, good, {})
        for bad in ({"code": 5371602}, {"code": Long(5371601)}, {"errmsg": ""}, {"writeErrors": []},
                    {"cursor": {}}, {"ok": 1}):
            self.assertRaises(Violation, check, step.expect, {**good, **bad}, {})

    def test_no_credit_for_partial_or_mislabeled_history(self):
        plans = self.pair("window_avg_documents_unsorted")
        raw, client = plans
        for plan in plans:
            for pos in range(1, 5):
                report = operator_usage.audit(entries(plans, (plan.name, pos)))["constraints"]
                self.assertEqual(report["incomplete"], [{"history": raw.name, "raw": plan != raw,
                                                         "driver": plan != client}])
                self.assertEqual(report["roles"]["window"]["complete"], 0)
        self.assertRaises(ValueError, operator_usage.audit, entries([client]))
        self.assertRaises(ValueError, operator_usage.audit, list(entries(plans))[:-1])
        changed = replace(raw, steps=(raw.steps[0], raw.steps[-1], *raw.steps[2:]))
        self.assertRaises(ValueError, operator_usage.audit, entries([changed, client]))
        with self.assertRaisesRegex(ValueError, "invalid operator constraint history"):
            contract.validate([changed], contract.rulebook())
        updated = replace(client.steps[2], subject=replace(client.steps[2].subject, operator="$max"))
        with self.assertRaisesRegex(ValueError, "invalid operator constraint history"):
            contract.validate([replace(client, steps=(*client.steps[:2], updated, client.steps[3]))],
                              contract.rulebook(), layer="client")
