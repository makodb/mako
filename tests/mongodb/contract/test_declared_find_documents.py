"""Keep manual document witnesses separate from release-only null behavior."""

from dataclasses import replace
import unittest

import ledger
import option_evidence
import sources
from mongo80 import declared_find_documents as docs, fields, idl_inputs, scan_resume
from mongo80.terms import Binary, Undefined
from test_option_evidence import book, option, sites


class FindDocumentFields(unittest.TestCase):
    def test_strict_predictions_are_independent_of_the_omission_result(self):
        from mongo80.terms import Violation, check
        for raw, driver in zip(docs.histories(driver=False), docs.histories(driver=True), strict=True):
            server = raw.steps[4]
            client = driver.steps[4]
            self.assertEqual(client.review.rule, docs.DRIVER)
            self.assertEqual(server.review.rule, docs.STRICT if raw.name.endswith("queryOptions") else docs.MANUAL)
            event, = client.expect.fields["events"]
            reply = {"ok": 0, "code": 14, "errmsg": "expected object"}
            error = {"domain": "server", "code": 14, "message": "wrong field type"}
            result = {"success": False, "reply": reply, "events": [event], "error": error}
            check(server.review.expect, reply, {})
            check(client.review.expect, result, {})
            for changed in ({"events": []}, {"error": {**error, "code": 2}}, {"reply": {**reply, "code": 2}}):
                with self.assertRaises(Violation):
                    check(client.review.expect, {**result, **changed}, {})
            with self.assertRaises(Violation):
                check(server.expect, reply, {})

    def test_only_the_declared_serializer_ignores_null(self):
        types = {r["symbol"]: r for r in sources.rows("declarations") if "command" not in r}
        form = idl_inputs.Form
        for value, status in ((None, form.IGNORED), ({}, form.CHECKED), ({"x": 1}, form.CHECKED),
                              ("string", form.OUTSIDE), (Binary(b"x"), form.OUTSIDE), (Undefined(), form.CUSTOM)):
            self.assertIs(idl_inputs.matches("object_owned_nonempty_serialize", value, types, {}), status)
        self.assertIs(idl_inputs.matches("object_owned", None, types, {}), form.OUTSIDE)

    def test_null_control_cannot_count_as_a_manual_document_or_rejection(self):
        for key in docs.TYPED:
            plan = docs.history(key, driver=False)
            _, wrong, absent, empty, ignored, typed, _ = plan.steps
            self.assertNotIn(key, absent.request)
            self.assertEqual(empty.request, {**absent.request, key: {}})
            self.assertEqual(ignored.request, {**absent.request, key: None})
            self.assertEqual(ignored.expect, absent.expect)
            self.assertTrue(fields.omitted_find_document(ignored, key))
            self.assertFalse(fields.omitted_find_document(typed, key))
            counts, _ = ledger.options([plan])
            self.assertEqual(counts["ignoredFindDocuments"], 1)
            manual = book(option(key, label="document"))
            self.assertEqual(option_evidence.collect(manual, sites(ignored)),
                             option_evidence.collect(manual, sites()))
            for bad in (replace(ignored, rules=typed.rules), replace(ignored, expect=wrong.expect),
                        replace(ignored, request={**ignored.request, key: Undefined()})):
                with self.assertRaises(ValueError):
                    ledger.options([replace(plan, steps=(bad,))])

    def test_start_at_keeps_saved_position_for_control(self):
        for op in ("find", "aggregate"):
            steps = scan_resume.deleted(op, 0).steps
            for field, pair in ((scan_resume.AFTER, steps[-7:-5]), (scan_resume.START, steps[-5:-3])):
                bad, control = pair
                self.assertEqual(bad.request, {**control.request, field: "string"})
                self.assertEqual(bad.expect.fields["code"].value, 14)
