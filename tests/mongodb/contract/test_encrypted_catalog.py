import unittest

from mongo80 import encrypted_catalog as qe
from mongo80 import encrypted_crud
from mongo80.terms import Long, Violation, check


class EncryptedDeclarations(unittest.TestCase):
    def test_query_type_version_boundary(self):
        for kind in (*qe.STRING_QUERIES, "rangePreview"):
            for array in (False, True):
                step, *checks = qe.unsupported_query(kind, array).steps
                self.assertEqual(qe.QUERY["queryType"], "equality")
                self.assertEqual(qe.RANGE["queryType"], "range")
                positive = qe.encrypted(qe.RANGE if kind == "rangePreview" else qe.QUERY, array=array)
                request = step.request["encryptedFields"]
                item = request["fields"][0]
                query = item["queries"][0] if array else item["queries"]
                self.assertEqual(query["queryType"], kind)
                query["queryType"] = "range" if kind == "rangePreview" else "equality"
                self.assertEqual(request, positive)
                self.assertEqual([s.request["filter"]["name"] for s in checks], [qe.RECORDS, qe.ESC, qe.ECOC])
                with self.assertRaises(Violation):
                    check(step.expect, {"ok": 1}, {})
                with self.assertRaises(Violation):
                    check(step.expect, {"ok": 0}, {})

    def test_plain_field_operations_have_one_schema_at_the_declared_level(self):
        for verb in encrypted_crud.VERBS:
            for variant in ("explicit", "default", "missing", "type", "unknown"):
                plan = encrypted_crud.history(verb, variant)
                step, after, esc, ecoc = plan.steps[-4:]
                self.assertEqual((step.command, after.command), (verb, "find"))
                self.assertEqual([e.request["find"] for e in (esc, ecoc)], [qe.ESC, qe.ECOC])
                cmd = step.request
                if verb == "bulkWrite":
                    self.assertNotIn("encryptionInformation", cmd)
                    cmd, = cmd["nsInfo"]
                info = cmd["encryptionInformation"]
                if variant != "missing":
                    self.assertEqual(list(info["schema"]), [after.request["$db"] + "." + qe.RECORDS])
                self.assertEqual("type" in info, variant in ("explicit", "missing"))
                if variant == "explicit":
                    self.assertIs(info["crudProcessed"], False)
                if variant in ("missing", "type", "unknown"):
                    check(step.expect, {"ok": 0, "code": 14, "errmsg": "bad schema"}, {})
                    with self.assertRaises(Violation):
                        check(step.expect, {"ok": 1, "writeErrors": [{"code": 14}]}, {})
                    rows = after.expect.fields["cursor"].fields["firstBatch"]
                    check(rows, [{"_id": 1, "score": 3}, {"_id": 2, "score": 4}], {})

    def test_driver_lifecycle_checks_order_owner_and_cleanup(self):
        for program in qe.clients():
            initial, create, *rest = program.steps
            expected = create.expect.fields["events"]
            created = [e["command"].fields.get("create") for e in expected]
            self.assertEqual(created[:3], [qe.ESC, qe.ECOC, qe.RECORDS])
            succeeds = create.expect.fields["success"]
            self.assertEqual(len(expected), 4 if succeeds else 3)
            if succeeds:
                self.assertEqual(expected[-1]["name"], "createIndexes")
            events = [{**e, "command": e["command"].fields} for e in expected[:3]]
            check(expected[:3], events, {})
            with self.assertRaises(Violation):
                check(expected[:3], [events[1], events[0], events[2]], {})
            catalog, drop, empty, repeat, after = rest[-5:]
            self.assertEqual(len(catalog.expect.fields["rows"].members), 3 if succeeds else 2)
            self.assertEqual(drop, repeat)
            self.assertEqual(initial, empty)
            self.assertEqual(initial, after)
            with self.assertRaises(Violation):
                check(after.expect.fields["rows"], [{"name": qe.ESC}], {})
            for i, event in enumerate(drop.expect.fields["events"]):
                command = {"drop": created[i]}
                check(event["command"], command, {})
                with self.assertRaises(Violation):
                    check(event["command"], {**command, **create.request["opts"]}, {})

    def test_unsupported_multi_delete_and_raw_limit_zero_are_independent(self):
        h = encrypted_crud.restricted("multi_delete")
        step, read = h.steps[-4:-2]
        self.assertEqual(step.review.rule, "qe.delete_unsupported")
        success = {"ok": 1, "n": 2}
        check(step.expect, success, {})
        with self.assertRaises(Violation):
            check(step.review.expect, success, {})
        failure = {"ok": 0, "code": 2, "errmsg": "multi"}
        check(step.review.expect, failure, {})
        with self.assertRaises(Violation):
            check(step.expect, failure, {})
        check(read.expect.fields["cursor"].fields["firstBatch"], [], {})

    def test_modified_postimage_is_checked_separately_from_allowed_preimage(self):
        valid = encrypted_crud.history("findAndModify", "explicit")
        step, read = valid.steps[-4:-2]
        self.assertIs(step.request["new"], False)
        check(step.expect.fields["value"], {"_id": 1, "score": 3}, {})
        rows = read.expect.fields["cursor"].fields["firstBatch"]
        check(rows, [{"_id": 1, "score": 4}, {"_id": 2, "score": 4}], {})
        for option, label in (("new", "postimage"), ("fields", "projection")):
            invalid = encrypted_crud.restricted(label)
            bad, read = invalid.steps[-4:-2]
            self.assertTrue(bad.request[option])
            with self.assertRaises(Violation):
                check(bad.expect, {"ok": 1, "value": {"_id": 1, "score": 4}}, {})
            rows = read.expect.fields["cursor"].fields["firstBatch"]
            check(rows, [{"_id": 1, "score": 3}, {"_id": 2, "score": 4}], {})

    def test_single_query_with_exact_range_parameters(self):
        for array in (False, True):
            query = qe.encrypted(qe.RANGE, array=array, **qe.STATES)
            predicate = qe.schema(query)
            check(predicate, query, {})
            other = qe.encrypted(qe.RANGE, array=not array, **qe.STATES)
            check(predicate, other, {})
            for field, value in (("precision", 0), ("sparsity", 2), ("trimFactor", 0),
                                 ("min", 1), ("max", 101.0), ("contention", Long(2))):
                with self.assertRaises(Violation):
                    check(predicate, qe.encrypted({**qe.RANGE, field: value}, array=array, **qe.STATES), {})
            with self.assertRaises(Violation):
                check(predicate, {**query, "fields": query["fields"] * 2}, {})
            with self.assertRaises(Violation):
                check(predicate, {**query, "escCollection": qe.ECOC}, {})

    def test_compaction_has_empty_state_and_correlates_owner_identity(self):
        plan = qe.compact("default")
        step, = [s for s in plan.steps if s.command == qe.COMPACT]
        self.assertEqual(step.request["compactionTokens"], {"private": qe.INERT})
        self.assertEqual(len(qe.INERT.data), 32)
        self.assertEqual(sum(s.command == "find" for s in plan.steps), 6)
        check(step.expect, {"ok": 1, "stats": qe.statistics()}, {})
        for name, fields in qe.statistics().items():
            for key in fields:
                for wrong in (Long(1), 0, False):
                    stats = qe.statistics()
                    stats[name][key] = wrong
                    with self.assertRaises(Violation):
                        check(step.expect, {"ok": 1, "stats": stats}, {})
        for h in qe.histories():
            if not h.name.startswith("qe_compact_"):
                continue
            self.assertEqual(h.profile, "replica")
            descriptions = [s for s in h.steps if s.command == "listCollections" and not s.request["nameOnly"]]
            a, *rest = [s for s in descriptions if s.request["filter"]["name"] == qe.RECORDS]
            def owner(s):
                return s.expect.fields["cursor"].fields["firstBatch"][0].fields["info"].fields["uuid"]
            self.assertIsInstance(owner(a), qe.Bind)
            repeated = h.name in ("qe_compact_bad_type", "qe_compact_below", "qe_compact_above")
            self.assertEqual(len(rest), 2 if repeated else 1)
            for b in rest:
                self.assertIsInstance(owner(b), qe.Ref)
                self.assertEqual(owner(a).name, owner(b).name)
            self.assertEqual(h.steps[-1].request["filter"]["name"], qe.ECOC + ".compact")

    def test_padding_retry_changes_only_the_factor(self):
        for invalid, bound in ((-0.01, 0.0), (1.01, 1.0)):
            plan = qe.compact("padding", factor=invalid, accepted=False)
            bad, good = [s for s in plan.steps if s.command == qe.COMPACT]
            self.assertIn("qe.deny", bad.rules)
            self.assertEqual(bad.request["anchorPaddingFactor"], invalid)
            self.assertEqual({**bad.request, "anchorPaddingFactor": bound}, good.request)
            check(good.expect, {"ok": 1, "stats": qe.statistics()}, {})

    def test_failed_compaction_keeps_the_original_queue_until_retry(self):
        plan = qe.compact("bad_type", token="invalid", accepted=False)
        a, b, c = [s for s in plan.steps if "qe.rename" in s.rules]
        self.assertEqual([s.request["filter"]["name"] for s in (a, b, c)], [qe.ECOC, qe.TEMP, qe.ECOC])
        env = {}
        old = qe.Binary(b"a" * 16, 4)
        new = qe.Binary(b"b" * 16, 4)
        def verify(s, name, uid):
            entry, = s.expect.fields["cursor"].fields["firstBatch"]
            check(entry, {"name": name, "type": "collection", "info": {"uuid": uid}}, env)
        verify(a, qe.ECOC, old)
        with self.assertRaises(Violation):
            verify(b, qe.TEMP, new)
        verify(b, qe.TEMP, old)
        with self.assertRaises(Violation):
            verify(c, qe.ECOC, old)
        verify(c, qe.ECOC, new)
