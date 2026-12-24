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
        self.assertEqual(summary["roles"]["group"], {"cases": 125, "commandErrors": 125, "passedRaw": 125,
                                                      "passedC": 125, "passedBoth": 125, "forms": 23, "complete": 23})
        self.assertEqual(summary["roles"]["expression"], {"cases": 90, "commandErrors": 90, "passedRaw": 90,
                                                           "passedC": 90, "passedBoth": 90, "forms": 54, "complete": 54})
        shared = ("and", "avg", "literal", "max", "min", "or", "stdDevPop", "stdDevSamp", "sum", "toHashedIndexKey")
        self.assertEqual(summary["documentGrammarOnly"], ["expression $" + name for name in shared])
        self.assertEqual(summary["incomplete"], [])

    def test_array_key_is_one_expression_and_retains_bson_width(self):
        raw, _ = self.pair("expression_toHashedIndexKey_sibling")
        step = raw.steps[1]
        namespace = "contract." + step.request["aggregate"]
        expected = {"_id": 1, "empty": Long(8849948234993459283), "words": Long(-2938911267422831539),
                    "computed": Long(-2938911267422831539), "literal": Long(12), "pair": Long(12)}
        for patch in ({}, {"literal": Long(13)}, {"pair": 12}, {"computed": Long(0)}, {"empty": Long(1)}):
            cursor = {"id": Long(0), "ns": namespace, "firstBatch": [{**expected, **patch}]}
            value = {"ok": 1.0, "cursor": cursor}
            if patch:
                self.assertRaises(Violation, check, step.expect, value, {})
            else:
                check(step.expect, value, {})

    def test_expression_value_and_arity_are_separate_constraints(self):
        def value(name):
            plan, _ = self.pair("expression_anyElementTrue_" + name)
            return [s.request["pipeline"][-1]["$project"]["result"]["$anyElementTrue"]
                    for s in plan.steps[1:3]]

        self.assertEqual(value("short"), [["$x"], []])
        self.assertEqual(value("long"), [["$x"], ["$x", "$x"]])
        self.assertEqual(value("scalar"), [["$x"], ["$a"]])
        plan, _ = self.pair("expression_sum_sibling")
        before, after = (s.request["pipeline"][-1]["$project"]["result"] for s in plan.steps[1:3])
        self.assertEqual(after, {**before, "extra": 1})

    def test_expression_rejection_requires_the_correct_operator_and_condition(self):
        for case, codes in (("log_zero", (28758,)), ("log_base_zero", (28759,)),
                            ("setUnion_right", (17043, 5126900, 7158100)),
                            ("setEquals_left", (17044, 5126900, 7158100))):
            plan, _ = self.pair("expression_" + case)
            expected = plan.steps[2].expect
            for code in (28758, 28759, 17043, 17044, 5126900, 7158100, 999):
                value = {"ok": 0, "code": code, "errmsg": "invalid input"}
                if code in codes:
                    check(expected, value, {})
                else:
                    self.assertRaises(Violation, check, expected, value, {})

    def test_group_arity_and_count_failures_are_separate(self):
        array, _ = self.pair("group_push_array_value")
        expected = array.steps[1].request["pipeline"][1]["$group"]["result"]
        rejected = array.steps[2].request["pipeline"][1]["$group"]["result"]
        self.assertEqual(expected["$push"]["$literal"], rejected["$push"])
        self.assertEqual(rejected["$push"], [4, 5, 6])
        for name in ("minN", "maxN", "firstN", "lastN", "bottomN", "topN"):
            for label, code in (("string", 5787902), ("fraction", 5787903), ("zero", 5787908), ("negative", 5787908)):
                program, _ = self.pair(f"group_{name}_{label}")
                reply = {"ok": 0.0, "code": code, "errmsg": "count rejected"}
                check(program.steps[2].expect, reply, {})
                check(program.steps[2].expect, {**reply, "code": 7548606}, {})
                for wrong in {5787902, 5787903, 5787908, 5787906, 8155708} - {code}:
                    self.assertRaises(Violation, check, program.steps[2].expect, {**reply, "code": wrong}, {})

    def test_unspecified_error_still_requires_the_same_code(self):
        _, program = self.pair("group_count_fields")
        step = program.steps[2]
        event = {"name": "aggregate", "database": "contract", "command": step.request["command"]}
        reply = {"ok": 0, "code": 55, "errmsg": "rejected"}
        error = {"domain": "server", "code": 55, "message": "rejected"}
        result = {"events": [event], "success": False, "error": error, "reply": reply}
        check(step.expect, result, {})
        for incoming, returned in ((1, 2), (0, 0), (-1, -1), (True, True), (55, 55.0)):
            bad = {**result, "reply": {**reply, "code": incoming}, "error": {**error, "code": returned}}
            self.assertRaises(Violation, check, step.expect, bad, {})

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
