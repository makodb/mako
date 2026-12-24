import unittest

from mongo80 import candidate_keys as cases, idl_callbacks, idl_inputs, move_option_pairs
from mongo80.terms import Long, Number
import sources


class ShardNames(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.types = {r["symbol"]: r for r in sources.rows("declarations") if "command" not in r}

    def status(self, pattern):
        field = {"name": "key", "type": "KeyPattern", "validator": {"callback": idl_callbacks.KEY}}
        return idl_inputs.domain(field, pattern, self.types, {})

    def test_numeric_orders_paths_and_exceptions(self):
        invalid = list(cases.invalid())
        self.assertEqual(len(invalid), 30)
        for pattern in invalid:
            self.assertIs(self.status(pattern), idl_inputs.Form.OUTSIDE)
        for pattern in ({"a": 1}, {"a": 1.0}, {"a": Long(1)}, {"a": "hashed"}, {"a$": 1},
                        {"a": 1.0, "b": 1.0}, {"a.$id": 1}, {"a.$ref": 1}, {"a.$db": 1},
                        {"a": 1, "a.b": 1.0, "a.b.c": 1.0}, {"a.b$": 1}):
            self.assertIs(self.status(pattern), idl_inputs.Form.CHECKED)
        for pattern in ({"a": True}, {"a": "hashed", "b": "hashed"}):
            self.assertIs(self.status(pattern), idl_inputs.Form.CUSTOM)

    def test_all_invalid_candidates_then_full_metrics_for_the_same_index(self):
        plan, = cases.histories(driver=False)
        for step in plan.steps[2:-4]:
            self.assertEqual(step.expect.fields["ok"], Number(0))
            self.assertTrue(set(cases.analysis.OUTPUT).issubset(step.expect.absent))
            self.assertIs(self.status(step.request["key"]), idl_inputs.Form.OUTSIDE)
        ok = plan.steps[-4:-1]
        self.assertEqual([type(s.request["key"]["code"]) for s in ok], [int, Long, float])
        self.assertEqual(ok[0].expect, ok[1].expect)
        self.assertEqual(ok[0].expect, ok[2].expect)
        self.assertEqual(plan.steps[-1].command, "find")
        self.assertTrue(cases.independent(plan, 3))
        self.assertFalse(cases.independent(plan, 2))

    def test_nonempty_id_is_independent_of_registration(self):
        field = {"type": "shard_id", "validator": {"callback": idl_callbacks.SHARD}}
        for name, status in (("", idl_inputs.Form.OUTSIDE), ("my_shard_id", idl_inputs.Form.CHECKED),
                             ("unregistered", idl_inputs.Form.CHECKED), ("rs/host", idl_inputs.Form.CUSTOM)):
            self.assertIs(idl_inputs.domain(field, name, self.types, {}), status)
        for driver in (True, False):
            plans = list(move_option_pairs.histories(driver=driver))
            for plan in plans[2:]:
                calls = [s for s in plan.steps if s.command == "moveRange"]
                docs = [s.request["command"] if driver else s.request for s in calls]
                empty, missing, valid = docs[-3:]
                self.assertEqual(empty, {**valid, "toShard": ""})
                self.assertEqual(missing, {**valid, "toShard": "unregistered"})
