"""A declaration pair changes only its field and checks independent catalog state."""

import unittest

import option_evidence
from mongo80 import declared_catalog as pairs, fields, stable_client
from mongo80.terms import Binary, Number, Violation, check


class DeclaredCatalog(unittest.TestCase):
    def test_single_changed_field_and_monitored_comparison(self):
        subjects = list(pairs.subjects())
        self.assertEqual(len(set(subjects)), 15)
        for command, path in subjects:
            with self.subTest(command=command, path=path):
                raw = pairs.history(command, path, driver=False)
                first, bad, state, control = raw.steps[:4]
                self.assertEqual(bad.command, command)
                self.assertEqual(bad.expect.fields["ok"], Number(0))
                self.assertEqual(control.expect.fields["ok"], Number(1))
                self.assertEqual(list(fields.values(bad.request, path)), [Binary(b"wrong")])
                self.assertTrue(option_evidence.only_change(bad.request, control.request, path))
                changed = {**bad.request, "$db": "other"}
                self.assertFalse(option_evidence.only_change(changed, control.request, path))
                self.assertEqual(first.command, "listCollections" if command == "create" else "create")
                self.assertIn(state.command, ("listIndexes", "listCollections"))
                self.assertTrue(all(len(s.request["$db"].encode()) < 64 for s in raw.steps))
        clients = stable_client.ordinary(pairs.histories(driver=True))
        for (command, path), client in zip(subjects, clients, strict=True):
            bad, control = client.steps[1:4:2]
            self.assertFalse(bad.expect.fields["success"])
            self.assertTrue(control.expect.fields["success"])
            reply, error = (bad.expect.fields[k].fields["code"] for k in ("reply", "error"))
            self.assertEqual(error.name, reply.name)
            self.assertTrue(option_evidence.only_change(
                bad.expect.fields["events"][0]["command"].fields,
                control.expect.fields["events"][0]["command"].fields, path))

    def test_no_partial_build_or_create(self):
        for command, path in pairs.subjects():
            plan = pairs.history(command, path, driver=False)
            between = plan.steps[2].expect.fields["cursor"].fields["firstBatch"]
            primary = {**pairs.catalog.PRIMARY, "v": 2}
            if command == "create":
                check(between, [], {})
                partial = [{"name": pairs.COLL}]
            else:
                check(between, [primary], {})
                partial = [primary, {**pairs.catalog.SECOND, "v": 2}]
            with self.assertRaises(Violation):
                check(between, partial, {})
            if command == "createIndexes":
                changed = plan.steps[-1].expect.fields["cursor"].fields["firstBatch"]
                check(changed, partial, {})
                with self.assertRaises(Violation):
                    check(changed, [primary], {})

    def test_command_failure_must_have_no_cursor(self):
        error = {"ok": 0, "code": 14, "errmsg": "invalid"}
        for plan in pairs.histories(driver=False):
            pattern = plan.steps[1].expect
            check(pattern, error, {})
            for extra in ({"cursor": {}}, {"writeErrors": []}, {"code": 0}, {"ok": 1}):
                with self.assertRaises(Violation):
                    check(pattern, {**error, **extra}, {})
