import unittest

from mongo80 import collection_guards as model
from mongo80.terms import Binary, Long, Unsupported, Violation, check


class CollectionGuards(unittest.TestCase):
    def test_guard_crosses_an_independent_catalog_and_an_old_generation(self):
        for verb in model.VERBS:
            for source in ("other", "retired"):
                plan = model.guarded(verb, source)
                item, = [s for s in plan.steps if "identity." + verb.lower() in s.rules]
                self.assertEqual(item.command, verb)
                request = item.request["nsInfo"][0] if verb == "bulkWrite" else item.request
                token = request["collectionUUID"]
                env = {token.name: Binary(b"u" * 16, 4)}
                error = {"ok": 0, "code": 361, "errmsg": "wrong uuid", "db": "catalog_" + plan.name,
                         "expectedCollection": "records", "collectionUUID": env[token.name],
                         "actualCollection": "neighbor" if source == "other" else None}

                def reply(fields):
                    if verb in ("insert", "update", "delete"):
                        item = {k: v for k, v in fields.items() if k != "ok"}
                        return {"ok": 1, "n": 0, "nModified": 0, "writeErrors": [{"index": 0, **item}]}
                    if verb != "bulkWrite":
                        return fields
                    counts = dict.fromkeys(model.bulk.COUNTS, 0)
                    return {"ok": 1, **counts, "nErrors": 1,
                            "cursor": {"id": Long(0), "ns": "admin.$cmd.bulkWrite",
                                       "firstBatch": [{**fields, "n": 0, "idx": 0}]}}

                check(item.expect, reply(error), env)
                if verb in model.WRITES:
                    for bad in (error, {**reply(error), "ok": 0}):
                        with self.assertRaises(Violation):
                            check(item.expect, bad, env)
                    if verb != "bulkWrite":
                        for key, value in (("n", 1), ("writeErrors", []), ("code", 361)):
                            with self.assertRaises(Violation):
                                check(item.expect, {**reply(error), key: value}, env)
                for change in ({"actualCollection": "records"}, {"expectedCollection": "neighbor"},
                               {"db": "wrong"}, {"code": 11000}, {"collectionUUID": Binary(b"x" * 16, 4)}):
                    with self.assertRaises(Violation):
                        check(item.expect, reply({**error, **change}), env)
                tail = [s for s in plan.steps[plan.steps.index(item)+1:] if s.command == "find"]
                primary, neighbor = [s.expect.fields["cursor"].fields["firstBatch"] for s in tail]
                self.assertEqual(primary[0]["score"], 30 if source == "retired" else 3)
                self.assertEqual(neighbor, [{"_id": 1, "score": 3}, {"_id": 2, "score": 4}])
                if verb == "collMod":
                    self.assertEqual(primary[-1], {"_id": 8, "score": -1})

    def test_statement_errors_are_atomic_and_placeholders_can_repeat(self):
        plans = model.statement_histories()
        self.assertEqual(len(plans), len(model.WRITES) * 10)
        original = [{"_id": 1, "score": 3}, {"_id": 2, "score": 4}]
        for plan in plans:
            step = plan.steps[2]
            result = plan.steps[-1].expect.fields["cursor"].fields["firstBatch"]
            if "statement.assigned" in step.rules:
                self.assertNotEqual(result, original)
                self.assertTrue(("stmtId" in step.request) ^ ("stmtIds" in step.request))
                continue
            self.assertEqual(original, result)
            bad = {"ok": 0, "code": 72, "errmsg": "invalid"}
            check(step.expect, bad, {})
            with self.assertRaises(Violation):
                check(step.expect, {**bad, "writeErrors": []}, {})
            if "statement.duplicate" in step.rules:
                with self.assertRaises(Violation):
                    check(step.expect, {**bad, "code": 2}, {})
        with self.assertRaises(Unsupported):
            model.guarded("getMore", "current")
