from copy import deepcopy
from dataclasses import replace
import unittest

import conditional
import driver
from mongo80 import decimal128, qe_explicit as x, qe_prose, qe_range as r, queryable as q
from mongo80.terms import Binary, Long, Millis, Violation, check, resolve
import published_qe_range as audit
import sources


class RangeTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.inputs = sources.rows("qe_inputs")
        cls.cases = list(audit.cases(cls.inputs))
        cls.programs = {p.name: p for p in x.histories(cls.inputs)}

    def test_published_operations_are_covered_without_claiming_automatic_analysis(self):
        rows = sources.rows("unified")
        assertions = sources.rows("assertions")
        records = [item for item in sources.rows("conditional") if item["model"] == "qe_range"]
        self.assertTrue(conditional.identical(records, self.cases))
        self.assertEqual(len(records), 159)
        self.assertEqual(sum(len(item["operations"]) for item in records), 453)
        self.assertEqual(sum("explicitHistory" in item for item in records), 155)
        for item in records:
            if "explicitHistory" in item:
                self.assertIn(item["explicitHistory"], self.programs)
        entry = records[0]
        i = next(i for i, row in enumerate(rows) if conditional.key(row) == conditional.key(entry))
        assertions[i]["sites"][-1]["status"] = "modeled"
        with self.assertRaises(ValueError):
            conditional.summarize(rows, assertions, sources.rows("conditional"), self.inputs, sources.rows("vault_keys"))

    def test_wrong_bound_then_same_value_with_declared_bson_type(self):
        for domain in map(r.Domain, r.TYPES):
            row, = [item for item in self.cases if item["suite"] == domain.source
                    and item["description"].startswith("Wrong type: Find")]
            self.assertEqual(row["requires"], ["automaticQueryAnalysis"])
            if not domain.bounded:
                self.assertNotIn("explicitHistory", row)
                with self.assertRaises(ValueError):
                    x.wrong_bound(domain, self.inputs)
                continue
            self.assertEqual(row["explicitCheck"], "reject")
            steps = self.programs[row["explicitHistory"]].steps
            i, = [n for n, s in enumerate(steps) if x.BOUND in s.rules]
            wrong, right, find = steps[i:i + 3]
            for step, bad in ((wrong, True), (right, False)):
                value = step.request["expression"]["$and"][0][domain.path]["$gte"]
                self.assertIs(type(value), type(domain.value(0, wrong=bad)))
                self.assertEqual(value, domain.value(0, wrong=bad))
            rejection = dict(success=False, clientEncryptionError=True, events=[], error=1)
            check(wrong.expect, rejection, {})
            with self.assertRaises(Violation):
                check(wrong.expect, dict(rejection, value={}), {})
            for s in (find, steps[-1]):
                self.assertEqual([row.fields for row in s.expect.fields["rows"]], [domain.doc(0)])

    def test_type_identity_and_constraints(self):
        for name, zero in zip(r.TYPES, (Millis(0), decimal128.parse("0.0"), decimal128.parse("0.0"),
                                        0.0, 0.0, 0, Long(0)), strict=True):
            domain = r.Domain(name)
            self.assertIs(type(domain.value(0)), type(zero))
            self.assertEqual(domain.value(0), zero)
            params = domain.options()
            self.assertIs(type(params["sparsity"]), Long)
            self.assertIs(type(params["trimFactor"]), int)
            self.assertEqual("min" in params and "max" in params, domain.bounded)
            self.assertEqual("precision" in params, domain.fractional and domain.bounded)
            if name == "Decimal":
                self.assertEqual(audit.requirements(domain)[0]["topologies"], ["replicaset"])
            count = 25 if domain.bounded else 17
            self.assertEqual(len(list(r.scenarios(domain))), count)
            with self.assertRaises(ValueError):
                domain.value(True)
        with self.assertRaises(ValueError):
            r.Domain("String")

    def test_interval_limits_and_lowering(self):
        d = r.Domain("Long")
        for op in ("$eq", "$in"):
            p = r.Predicate(((op, 1),))
            expr = p.expression(d)
            self.assertEqual(expr, {"$and": [{d.path: {"$gte": Long(1)}}, {d.path: {"$lte": Long(1)}}]})
            self.assertEqual(p.select(d, (0, 1, 2)), [d.doc(1)])
        for op, bound in (("$gt", 200), ("$lt", 0)):
            p = r.Predicate(((op, bound),))
            self.assertTrue(p.error(d))
            with self.assertRaises(ValueError):
                p.select(d, (0, 200))
        for op in ("$lt", "$gt"):
            self.assertEqual(r.Predicate(((op, 1),)).select(d, (1,)), [])
        with self.assertRaises(ValueError):
            r.Predicate((("$gt", 0), ("$gte", 1)))

    def test_only_checked_payloads_may_cross_calls(self):
        program = self.programs["qe-range-int"]
        i = next(i for i, s in enumerate(program.steps) if x.EXPR in s.rules)
        encrypt, find = program.steps[i:i + 2]
        key = r.Domain("Int").path
        payload = Binary(b"test", 6)
        other = Binary(b"replacement", 6)

        def expression(value):
            return {"$and": [{key: {"$gt": value}}]}

        with self.assertRaises(Violation):
            resolve(find.request, {})
        env = {}
        check(encrypt.expect, {"success": True, "value": expression(payload), "events": []}, env)
        self.assertEqual(resolve(find.request, env)["filter"], expression(payload))
        command = find.expect.fields["events"][0]["command"]
        actual = resolve(command.fields, env)
        check(command, actual, env)
        with self.assertRaises(Violation):
            check(command, {**actual, "filter": expression(other)}, env)
        for wrong in (Binary(b"test"), Binary(b"", 6), 0):
            with self.assertRaises(Violation):
                check(encrypt.expect, {"success": True, "value": expression(wrong), "events": []}, {})

    def test_prose_examples_and_rejection_scope(self):
        for config, plan in zip(r.TYPES, qe_prose.histories(self.inputs), strict=True):
            domain = qe_prose.Domain(config)
            cursors = [s for s in plan.steps if "rows" in s.expect.fields]
            self.assertEqual([[row.fields["_id"] for row in s.expect.fields["rows"]] for s in cursors],
                             [[1, 2, 3], [0, 1], [3], [0, 1], [0, 1, 2, 3]])
            self.assertEqual(cursors[3].request["filter"]["$expr"]["$and"][0]["$lt"][0], "$" + domain.path)
            self.assertEqual(sum(qe_prose.REJECT in s.rules for s in plan.steps),
                             2 * domain.bounded + int(not domain.fractional))
            encrypt, decrypt = (s for s in plan.steps if qe_prose.ROUND_TRIP in s.rules)
            env = {}
            cipher = Binary(b"sample", 6)
            check(encrypt.expect, {"events": [], "success": True, "value": cipher}, env)
            self.assertEqual(resolve(decrypt.request, env)["value"], cipher)
            if domain.bson == "decimal":
                with self.assertRaises(Violation):
                    check(decrypt.expect, {"events": [], "success": True, "value": decimal128.parse("6.0")}, env)

    def test_driver_rejects_substitutions(self):
        plan = deepcopy(self.programs["qe-range-int"])
        step = next(s for s in plan.steps if "sparsity" in s.request)
        step.request["sparsity"] = 1
        with self.assertRaises(ValueError):
            driver.live_encryption("unused", 23417, plan, {})
        with self.assertRaises(ValueError):
            driver.connection_string(23417, replace(plan, profile=q.vault.PROFILE), None)
        fail = x.failure("encrypt", value=-1).expect
        observation = {"success": False, "error": 1, "events": [], "clientEncryptionError": True}
        check(fail, observation, {})
        for change in ({"value": Binary(b"test", 6)}, {"clientEncryptionError": False},
                       {"error": False}, {"events": [{"name": "find"}]}):
            with self.assertRaises(Violation):
                check(fail, {**observation, **change}, {})
