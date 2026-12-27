"""The release grammar is checked independently of target replies."""

import unittest

from mongo80 import collation_catalog as c, stable_client
from mongo80.terms import Long, Unsupported, Violation, check, same_pattern


class LocaleGrammar(unittest.TestCase):
    def test_all_fields_have_individual_type_checks(self):
        self.assertEqual(set(c.ENGLISH), set(c.TYPES))
        self.assertEqual(len(set(c.LOCALES)), 37)
        self.assertIn("en_US\0", c.LOCALES)
        cases = list(c.rejected())
        self.assertEqual(len({label for label, *_ in cases}), len(cases))
        for field, bad in c.TYPES.items():
            self.assertIn(("type_" + field, "locale_type", c.en(**{field: bad}), 14), cases)
        for _, _, spec, _ in cases:
            with self.assertRaises(Unsupported):
                c.effective(spec)

    def test_catalog_after_rejection_precedes_reuse(self):
        rejects = list(c.rejected())
        for _, plan in zip(rejects, c.plans("test")):
            first, probe, valid, created = plan.steps
            self.assertEqual([s.command for s in plan.steps], ["create", "listCollections"] * 2)
            self.assertEqual(first.request["create"], valid.request["create"])
            self.assertEqual(probe.request, created.request)
            spec = valid.request["collation"]
            self.assertEqual(set(spec), {"locale"} | (set(first.request["collation"]) & set(c.ENGLISH)))
            self.assertEqual({**c.ENGLISH, **spec}, c.ENGLISH)
            new = created.expect.fields["cursor"].fields["firstBatch"]
            previous = probe.expect.fields["cursor"].fields["firstBatch"]
            row = {"type": "collection", "name": c.NAME, "options": {"collation": c.ENGLISH}}
            check(new, [row], {})
            check(previous, [], {})
            with self.assertRaises(Violation):
                check(previous, [row], {})
            with self.assertRaises(Violation):
                check(new, [{**row, "options": {"collation": c.FRENCH}}], {})

    def test_release_error_and_failure_shape(self):
        for plan in c.plans("test"):
            if "_reject_" not in plan.name:
                continue
            pattern = plan.steps[0].expect
            code = pattern.fields["code"]
            error = {"ok": 0, "errmsg": "X", "code": code if type(code) is int else 9}
            check(pattern, error, {})
            for bad in ({"ok": 1}, {"code": 0}, {"errmsg": ""}, {"cursor": {}}, {"writeErrors": []}):
                with self.assertRaises(Violation):
                    check(pattern, {**error, **bad}, {})
            if type(code) is int:
                with self.assertRaises(Violation):
                    check(pattern, {**error, "code": code + 1}, {})

    def test_strength_storage_and_index_inheritance(self):
        for value in (Long(1), 1, 1.0):
            result = c.effective(c.en(strength=value))
            self.assertTrue(same_pattern(result, {**c.ENGLISH, "strength": 1}))
        for value in (True, 0, 2.5, 6):
            with self.assertRaises(Unsupported):
                c.effective(c.en(strength=value))
        for plan in c.plans("test"):
            if "_allow_" not in plan.name:
                continue
            row, = plan.steps[1].expect.fields["cursor"].fields["firstBatch"]
            mode = row.fields["options"].fields["collation"]
            pattern = plan.steps[3].expect.fields["cursor"].fields["firstBatch"]
            indexes = [{**spec, "v": 2, "collation": mode} for spec in (c.SECOND, c.PRIMARY)]
            check(pattern, indexes, {})
            wrong = {**mode, "version": "0"}
            with self.assertRaises(Violation):
                check(pattern, [{**indexes[0], "collation": wrong}, indexes[1]], {})

    def test_driver_preserves_declared_types_and_binds_variable_errors(self):
        plans = c.histories(driver=False)
        clients = stable_client.ordinary(c.histories(driver=True))
        for plan, client in zip(plans, clients, strict=True):
            for step, call in zip(plan.steps, client.steps, strict=True):
                fields = call.expect.fields
                event, = fields["events"]
                request = {k: v for k, v in step.request.items() if k != "$db"}
                self.assertTrue(same_pattern(request, event["command"].fields))
                self.assertEqual(fields["success"], "code" not in step.expect.fields)
                if not fields["success"]:
                    reply = fields["reply"].fields["code"]
                    error = fields["error"].fields["code"]
                    if type(reply) is int:
                        self.assertEqual(reply, error)
                    else:
                        self.assertEqual(reply.name, error.name)
