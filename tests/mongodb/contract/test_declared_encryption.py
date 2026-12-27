"""Live witnesses for schema shapes must be independent of actual encrypted values."""

import unittest

import option_evidence
from mongo80 import declared_encryption as p, fields, stable_client
from mongo80.terms import Binary, Kind, Number, Violation, check, same_pattern


class DeclaredEncryption(unittest.TestCase):
    def test_isolated_path_replacement(self):
        inputs = list(p.inputs())
        self.assertEqual(len(set(inputs)), 57)
        plans = list(p.histories(driver=False))
        self.assertEqual(len({h.name for h in plans}), len(inputs))
        self.assertEqual(len({h.steps[0].request["$db"] for h in plans}), len(inputs))
        for (verb, path), plan in zip(inputs, plans, strict=True):
            with self.subTest(verb=verb, path=path):
                bad, control = [s for s in plan.steps if s.command == verb and fields.values(s.request, path)]
                self.assertEqual(fields.values(bad.request, path), [Binary(b"wrong")])
                self.assertEqual(bad.expect.fields["ok"], Number(0))
                self.assertEqual(control.expect.fields["ok"], Number(0 if path == p.RETIRED else 1))
                self.assertTrue(option_evidence.only_change(bad.request, control.request, path))
                self.assertEqual(plan.profile, "replica")

    def test_invalid_creation_and_removed_cache_are_observable(self):
        for path in p.CONFIG:
            plan = p.history("create", path, driver=False)
            success = 10 if path == p.RETIRED else 5
            for start in range(0, success, 5):
                observed = plan.steps[start + 1:start + 5]
                self.assertEqual([s.request["filter"]["name"] for s in observed],
                                 [p.qe.RECORDS, p.qe.ESC, p.qe.ECOC, p.qe.OLD_CACHE])
                for listed in observed:
                    self.assertEqual(listed.expect.fields["cursor"].fields["firstBatch"], [])
            good = plan.steps[success]
            options = good.request["encryptedFields"]
            self.assertNotIn("eccCollection", options)
            field, = options["fields"]
            self.assertTrue(Kind.UUID.accepts(field["keyId"]))
            self.assertEqual(type(field["queries"]) is list, "queries[]" in path)
            expected = plan.steps[success + 1].expect.fields["cursor"].fields["firstBatch"][0]
            pattern = expected.fields["options"].fields["encryptedFields"]
            check(pattern, options, {})
            with self.assertRaises(Violation):
                check(pattern, {**options, "fields": []}, {})

    def test_valid_and_invalid_metadata_effects(self):
        for verb in p.crud.VERBS:
            path = ("nsInfo[]." if verb == "bulkWrite" else "") + p.INFO + ".type"
            plan = p.history(verb, path, driver=False)
            bad, = (i for i, s in enumerate(plan.steps) if "declaration.information" in s.rules)
            old, new = plan.steps[bad + 1:bad + 4], plan.steps[-3:]
            self.assertEqual([s.command for s in old], ["find"] * 3)
            for a, b in zip(old[1:], new[1:], strict=True):
                self.assertTrue(same_pattern(a, b))
                self.assertEqual(b.expect.fields["cursor"].fields["firstBatch"], [])
            self.assertEqual(same_pattern(old[0], new[0]), verb in ("find", "aggregate", "count"))

    def test_compaction_reuses_owner_and_requires_zero_counters(self):
        plan = p.history(p.qe.COMPACT, p.INFO, driver=False)
        first, second = [i for i, step in enumerate(plan.steps) if step.command == p.qe.COMPACT]
        self.assertTrue(same_pattern(plan.steps[first + 1:second], plan.steps[second + 1:]))
        counters = plan.steps[second].expect.fields["stats"]
        self.assertTrue(all(n == 0 for group in counters.values() for n in group.values()))

    def test_client_keeps_raw_bson_and_compares_errors(self):
        clients = stable_client.ordinary(p.histories(driver=True))
        for (verb, path), client in zip(p.inputs(), clients, strict=True):
            bad, valid = [s for s in client.steps if s.command == verb and fields.values(s.request["command"], path)]
            self.assertFalse(bad.expect.fields["success"])
            self.assertEqual(valid.expect.fields["success"], path != p.RETIRED)
            for call in (bad, valid):
                event, = call.expect.fields["events"]
                actual = event["command"].fields
                self.assertTrue(same_pattern(fields.values(actual, path), fields.values(call.request["command"], path)))
                self.assertEqual(actual["$readPreference"], {"mode": "primaryPreferred"})
