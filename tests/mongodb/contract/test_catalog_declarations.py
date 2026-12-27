import unittest
from dataclasses import replace

import contract
from mongo80 import catalog_declarations as d
from mongo80 import catalog_storage as storage
from mongo80.terms import Long, Violation, check


class CatalogDeclarations(unittest.TestCase):
    def test_zero_flags_and_primary_definition_replace_only_the_bad_value(self):
        for label, path, value in (("scalar", "idIndex", d.PRIMARY), ("flags", "flags", 0)):
            plan = next(p for p in d.histories() if p.name == "decl_reject_" + label)
            bad, absent, control = plan.steps[:3]
            self.assertEqual(absent.expect.fields["cursor"].fields["firstBatch"], [])
            self.assertEqual(control.request, {**bad.request, path: value})

    def test_direct_temp_rejects_both_boolean_values_before_omission(self):
        plan = d.reject("temp", 14, temp="invalid")
        bad, _, disabled, _, enabled, _, create, _ = plan.steps
        for request, value in zip((bad, disabled, enabled), ("invalid", False, True), strict=True):
            self.assertEqual(request.request, {**create.request, "temp": value})
            with self.assertRaises(Violation):
                check(request.expect, {"ok": 1}, {})
        for absence in plan.steps[1:6:2]:
            self.assertEqual(absence.expect.fields["cursor"].fields["firstBatch"], [])

    def test_deprecated_flag_is_not_a_catalog_setting(self):
        create, catalog, _ = d.no_flags().steps
        self.assertEqual(create.request["flags"], 0)
        row, = catalog.expect.fields["cursor"].fields["firstBatch"]
        settings = row.fields["options"]
        check(settings, {}, {})
        for key in ("temp", "flags"):
            with self.assertRaises(Violation):
                check(settings, {key: 0}, {})

    def test_disabled_primary_and_versioned_primary(self):
        off = d.primary("disabled", autoIndexId=False)
        owner, indexes = off.steps[1:3]
        self.assertEqual({s.request["$db"] for s in off.steps}, {"local"})
        veto = d.reject("replicated", autoIndexId=False).steps[0].request["$db"]
        self.assertTrue(veto.startswith("catalog_decl_"))
        self.assertEqual(off.steps[3:5], off.steps[5:])
        item = {"type": "collection", "name": d.NAME}
        check(owner.expect.fields["cursor"].fields["firstBatch"], [item], {})
        with self.assertRaises(Violation):
            check(owner.expect.fields["cursor"].fields["firstBatch"], [{**item, "idIndex": d.PRIMARY}], {})
        check(indexes.expect.fields["cursor"].fields["firstBatch"], [], {})
        v1 = d.primary("first", idIndex={**d.PRIMARY, "v": 1, "name": "other"})
        pattern = v1.steps[-1].expect.fields["cursor"].fields["firstBatch"]
        check(pattern, [{**d.PRIMARY, "v": 1}], {})
        for bad in ({"v": 2}, {"name": "other"}, {"key": {"x": 1}}):
            with self.assertRaises(Violation):
                check(pattern, [{**d.PRIMARY, "v": 1, **bad}], {})

    def test_storage_profiles_and_temporary_replay_are_exactly_scoped(self):
        rules = contract.rulebook()
        enabled = storage.ids(True)
        disabled = storage.ids(False)
        self.assertEqual(enabled.profile, storage.PROFILE)
        self.assertEqual(disabled.profile, "standalone")
        for plan, other in ((enabled, disabled), (disabled, enabled)):
            self.assertNotEqual(plan.steps[0].expect, other.steps[0].expect)
            with self.assertRaisesRegex(ValueError, "storage profile"):
                contract.validate([replace(plan, profile=other.profile)], rules, "wire")
        for plan in storage.temporary():
            replay, before, rename, absent, after = plan.steps
            changed = dict(replay.request)
            cmd = changed["applyOps"][0]
            changed["applyOps"] = [{**cmd, "o": {**cmd["o"], "temp": True}}]
            modified = replace(replay, request=changed)
            with self.assertRaisesRegex(ValueError, "storage profile"):
                contract.validate([replace(plan, steps=(modified, *plan.steps[1:]))], rules, "wire")
            self.assertEqual(absent.expect.fields["cursor"].fields["firstBatch"], [])
            item, = after.expect.fields["cursor"].fields["firstBatch"]
            opts = item.fields["options"]
            stays = rename.request.get("stayTemp", False)
            check(opts, {"temp": True} if stays else {}, {})
            with self.assertRaises(Violation):
                check(opts, {} if stays else {"temp": True}, {})

    def test_legacy_options_cannot_leak_into_wrapped_build_output(self):
        h = d.options()
        step = next(s for s in h.steps if s.request.get("includeIndexBuildInfo")
                    and not s.request["includeBuildUUIDs"])
        pattern = step.expect.fields["cursor"].fields["firstBatch"]
        one, two = ({"spec": {**doc, "v": 2}} for doc in (d.PRIMARY, d.SECOND))
        check(pattern, [two, one], {})
        for bad in (one, two["spec"], {**two, "indexBuildInfo": {}},
                    {"spec": {**two["spec"], "someField": "someValue"}}):
            with self.assertRaises(Violation):
                check(pattern, [one, bad], {})

    def test_zero_batch_binds_a_live_cursor_and_requires_both_names_once(self):
        first, last = d.pages().steps[-2:]
        env = {}
        page = first.expect.fields["cursor"].fields
        check(page["id"], Long(27), env)
        self.assertEqual(last.request["getMore"].name, page["id"].name)
        self.assertEqual(last.request["collection"], "$cmd.listCollections")
        with self.assertRaises(Violation):
            check(page["id"], Long(0), {})
        rows = last.expect.fields["cursor"].fields["nextBatch"]
        one, two = rows.members
        check(rows, [two, one], {})
        for invalid in ([one], [one, one], [one, two, two]):
            with self.assertRaises(Violation):
                check(rows, invalid, {})
