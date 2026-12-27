import unittest

from mongo80 import key_vault as v, rotation_filters as f, vault_explicit as local
from mongo80.terms import Binary, Kind, Millis, Ref, Violation, check, resolve
import driver
import published_kms_rotation as audit
import sources


class FilterTests(unittest.TestCase):
    def setUp(self):
        self.inputs = sources.rows("vault_keys")
        self.plans = {p.name: p for p in f.histories(self.inputs)}

    def test_exact_predicates_and_counts(self):
        cases = [r for r in audit.cases(self.inputs) if r.get("explicitCheck") == "rotationSelection"]
        self.assertEqual(len(self.plans), 12)
        self.assertCountEqual(self.plans, [case["explicitHistory"] for case in cases])
        for case in cases:
            plan = self.plans[case["explicitHistory"]]
            op = case["operations"][0]
            query = op["arguments"]["filter"]
            count = op["expectResult"]["bulkWriteResult"]["matchedCount"]
            docs = case["initialData"][0]["documents"]
            selected, = [s for s in plan.steps if f.SELECT in s.rules]
            self.assertEqual(selected.request["command"]["filter"], query)
            expected = selected.expect.fields["reply"].fields["cursor"].fields["firstBatch"].members
            invoke, stored = [s for s in plan.steps if f.ROTATE in s.rules]
            fields = invoke.expect.fields["events"][-1]["command"].fields
            ids = [s.fields["q"]["_id"] for s in fields["updates"].statements]
            self.assertEqual(invoke.request["filter"], query)
            self.assertEqual(invoke.request["provider"], local.SECOND)
            self.assertEqual(len(ids), count)
            self.assertCountEqual(ids, [d["_id"] for d in expected])
            rows = stored.expect.fields["reply"].fields["cursor"].fields["firstBatch"].members
            self.assertEqual(f.aliases(rows), f.aliases(docs))
            for i, row in enumerate(rows):
                changed = row["_id"] in ids
                self.assertEqual(row["masterKey"]["provider"], local.SECOND if changed else "local")
                self.assertEqual(row["keyMaterial"].name, ("wrapped" if changed else "material") + str(i))
            decrypts = [s for s in plan.steps if s.request["api"] == v.PREFIX + "decrypt"]
            self.assertEqual([s.expect.fields["value"] for s in decrypts], f.aliases(docs))
            self.assertEqual([s.request["value"] for s in decrypts],
                             [Ref(f"sealed{i}", Kind.ENCRYPTED) for i in range(len(docs))])
            self.assertTrue(all(s.command == "find" for s in decrypts))
            with self.assertRaises(Violation):
                resolve(decrypts[0].request, {"sealed0": Binary(b"wrong subtype")})

    def test_material_is_fresh_and_correlated_by_generated_id(self):
        steps = next(iter(self.plans.values())).steps
        invoke, stored = [s for s in steps if f.ROTATE in s.rules]
        spec = invoke.expect.fields["events"][-1]["command"].fields["updates"]
        keys, rows, material = {"material0": Binary(b"original")}, [], {}
        for i, stmt in enumerate(spec.statements):
            fields = stmt.fields
            key = Binary(bytes([i]) * 16, 4)
            keys[fields["q"]["_id"].name] = key
            wrapped = Binary(bytes([i]))
            update = fields["u"]
            material[update["$set"]["keyMaterial"].name] = wrapped
            data = {**update["$set"], "keyMaterial": wrapped}
            rows.append({"q": {"_id": key}, "u": {**update, "$set": data}})
        env = dict(keys)
        check(spec, rows[::-1], env)
        self.assertEqual(env, {**keys, **material})
        first, second = [s.fields["q"]["_id"].name for s in spec.statements[:2]]
        with self.assertRaises(Violation):
            check(spec, rows, {})
        with self.assertRaises(Violation):
            check(spec, rows[1:], {**keys, first: keys[second]})
        for wrong in (rows[1:], [*rows, rows[0]], [dict(rows[0], q={"_id": v.NO_LOCAL}), *rows[1:]]):
            with self.assertRaises(Violation):
                check(spec, wrong, dict(keys))
        rows[0]["u"]["$set"]["keyMaterial"] = keys["material0"]
        with self.assertRaises(Violation):
            check(spec, rows, dict(keys))
        after = stored.expect.fields["reply"].fields["cursor"].fields["firstBatch"].members
        bound = next(d["updateDate"] for d in after if d["masterKey"]["provider"] == local.SECOND)
        clock = {bound.bounds[0].name: Millis(300)}
        check(bound, Millis(300), clock)
        with self.assertRaises(Violation):
            check(bound, Millis(299), clock)

    def test_filter_substitution_never_reaches_the_driver(self):
        plan = next(iter(self.plans.values()))
        invoke, _ = [s for s in plan.steps if f.ROTATE in s.rules]
        invoke.request["filter"] = {}
        with self.assertRaisesRegex(ValueError, "registered private replica"):
            driver.live_encryption("unused", 23417, plan, {})
