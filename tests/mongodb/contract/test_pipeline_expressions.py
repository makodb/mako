import unittest

from mongo80 import find_expressions, pipeline_expressions as p
from mongo80.terms import Bind, Kind, Number, Ref, Violation, check


def batch(step, driver):
    if driver:
        return step.expect.fields["rows"]
    return step.expect.fields["cursor"].fields["firstBatch"]


class PipelineExpressions(unittest.TestCase):
    def test_every_operator_has_both_operations_and_complete_reads(self):
        examples = list(find_expressions.examples())
        self.assertEqual(len(examples), 151)
        for driver, plans in ((False, p.histories()), (True, p.clients())):
            for plan, (symbol, (_, fields)) in zip(plans, examples, strict=True):
                self.assertTrue(plan.name.endswith(symbol[1:]))
                seed, multi, read, single, final = plan.steps
                self.assertEqual([s.command for s in plan.steps], ["insert", "update", "find", "update", "find"])
                change = multi.request["update"] if driver else multi.request["updates"][0]["u"]
                self.assertEqual(change[0]["$set"]["nextValue.value"], next(iter(fields.values())))
                self.assertEqual(change[0]["$set"]["priorValue"], "$nextValue")
                copy = single.request["update"] if driver else single.request["updates"][0]["u"]
                self.assertEqual(copy, change[-1:])
                if driver:
                    self.assertEqual(multi.request["api"], "mongoc_collection_update_many")
                    self.assertEqual(single.request["api"], "mongoc_collection_update_one")
                    self.assertEqual(multi.expect.fields["reply"].fields["modifiedCount"], 2)
                    self.assertEqual(single.expect.fields["reply"].fields["modifiedCount"], 0)
                else:
                    self.assertTrue(multi.request["updates"][0]["multi"])
                    self.assertFalse(single.request["updates"][0]["multi"])
                    self.assertEqual(multi.expect.fields["nModified"], Number(2, True))
                    self.assertEqual(single.expect.fields["nModified"], Number(0, True))
                earlier, later = batch(read, driver), batch(final, driver)
                self.assertEqual(earlier[-1], {"_id": 3, "selected": False})
                self.assertEqual(later[-1], earlier[-1])
                self.assertEqual([r["priorValue"] for r in earlier[:2]], [1, {"seed": 2}])
                for i, row in enumerate(earlier[:2]):
                    binding = row["nextValue"]
                    self.assertIsInstance(binding, Bind)
                    self.assertEqual(set(binding.kind), {"seed", "value"} if i else {"value"})
                    self.assertEqual(row["valueCopy"], Ref(binding.name))
                    self.assertEqual(later[i], dict(row, nextValue=row["valueCopy"]))

    def test_bind_after_validation_and_preserve_chosen_set_order(self):
        plan = next(h for h in p.histories() if h.name.endswith("_setUnion"))
        first, _, _ = batch(plan.steps[2], False)
        later = batch(plan.steps[4], False)[0]
        value = {"value": [3, 1, 2]}
        observed = {**first, "nextValue": value, "valueCopy": value}
        env = {}
        with self.assertRaises(Violation):
            check(first, dict(observed, valueCopy={"value": [1, 2, 3]}), env)
        self.assertEqual(env, {})
        check(first, observed, env)
        check(later, observed, env)
        for bad in (dict(observed, priorValue=value), dict(observed, nextValue={"value": [3, 2, 1]}),
                    dict(observed, valueCopy={"value": [3, 1, 2], "extra": 0})):
            with self.assertRaises(Violation):
                check(later, bad, env)

    def test_no_second_draw_or_width_change(self):
        for plan in p.clients():
            if not plan.name.endswith("_rand"):
                continue
            first, second, _ = batch(plan.steps[2], True)
            self.assertIs(first["nextValue"].kind["value"], Kind.UNIT_DOUBLE)
            value = {"value": 0.25, "seed": 2}
            row = dict(second, nextValue=value, valueCopy=value)
            env = {}
            check(second, row, env)
            changed = {"value": 0.75, "seed": 2}
            with self.assertRaises(Violation):
                check(batch(plan.steps[4], True)[1], dict(row, nextValue=changed, valueCopy=changed), env)
            with self.assertRaises(Violation):
                check(second, dict(row, valueCopy={**value, "seed": 2.0}), {})
            return
        self.fail("missing random expression")
