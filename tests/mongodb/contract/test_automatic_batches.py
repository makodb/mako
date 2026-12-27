"""Check document budgets, independent source predictions and report replay."""

import json
from dataclasses import replace
import unittest

import automatic_target as target
import bsoncodec
from mongo80 import automatic_batches as model
from mongo80.terms import Unsupported, Violation, check


class Batches(unittest.TestCase):
    def test_boundaries_follow_from_encoded_documents(self):
        cmd = {"bulkWrite": 1, "errorsOnly": True, "ordered": True}
        ns = {"ns": "batches.docs"}
        doc = {"_id": 0, "padding": ""}
        op = {"insert": 0, "document": doc}
        size = lambda x: len(bsoncodec.encode(x))
        self.assertEqual(size(doc), 28)
        budget = model.LIMIT - 1000 - size(cmd)
        self.assertEqual(model.C_SINGLE, budget - size(ns) - size(op))
        self.assertEqual(model.C_PAIR, budget // 2 - size(op))

    def test_large_single_and_ordinary_controls(self):
        for api in (model.COLLECTION, model.BULK):
            self.assertEqual(model.batches(api, 2_100_000, 1, automatic=True), [[0]])
            self.assertEqual(model.batches(api, 1_100_000, 2, automatic=False), [[0, 1]])
            self.assertEqual(model.batches(api, 730_000, 3, automatic=True), [[0, 1], [2]])
            with self.assertRaises(Unsupported):
                model.batches(api, model.C_PAIR, 2, automatic=True)
            with self.assertRaises(Unsupported):
                model.batches(api, True, 2, automatic=True)

    def test_c_budget(self):
        def split(n, count):
            return model.batches(model.BULK, n, count, automatic=True, c_budget=True)
        self.assertEqual(split(model.C_PAIR, 2), [[0, 1]])
        self.assertEqual(split(model.C_PAIR + 1, 2), [[0], [1]])
        self.assertEqual(split(model.C_SINGLE, 1), [[0]])
        self.assertEqual(split(model.C_SINGLE + 1, 1), [])

    def test_peer_checks_payload_and_namespace(self):
        req = {"api": model.BULK, "padding": 8, "count": 2}
        command = {**model.event(model.BULK, [1])["command"].fields, "$db": "admin"}
        with self.assertRaises(Violation):
            target.write(command, req)
        command["ops"][0]["document"]["padding"] = "x" * 8
        self.assertEqual(target.write(command, req), [1])
        for change in ({"ordered": False}, {"nsInfo": [{"ns": "batches.other"}]}, {"$db": "batches"}):
            with self.assertRaises(Violation):
                target.write({**command, **change}, req)
        with self.assertRaises(Violation):
            target.write(command, {**req, "padding": 9})

    def test_different_warnings(self):
        log = b"WARNING client-side-encryption: load crypt_shared\nINFO schema\n"
        self.assertEqual(target.warnings(log), {"schemaWarning": False, "libraryWarning": True})
        self.assertTrue(target.warnings(log + b"WARNING schema: empty")["schemaWarning"])

    def test_replay_separates_failed_step_from_c_check(self):
        plan = model.program(model.BULK, "single", 2_100_000, 1, model.SINGLE)
        step, = plan.steps
        sample = {**step.review.expect.fields, "schemaWarning": False, "libraryWarning": True}
        rows = [{"history": plan.name, "sample": sample}]
        verdict = [{"history": plan.name, "matched": True}]
        with self.assertRaises(Violation):
            check(step.expect, sample, {})
        self.assertEqual(target.summarize(rows, [plan], [], verdict), rows)
        for other in ([], [{"history": plan.name, "matched": False}]):
            with self.assertRaises(ValueError):
                target.summarize(rows, [plan], [], other)
        with self.assertRaises(ValueError):
            target.summarize(rows, [plan], [(plan.name, 1, step)], verdict)
        with self.assertRaises(ValueError):
            target.summarize([], [plan], [], [])

    def test_sorted_json_preserves_evidence(self):
        plan = model.program(model.COLLECTION, "local", 8, 2, model.LOCAL)
        step, = plan.steps
        event, = step.expect.fields["events"]
        doc = {**event["command"].fields, "$db": "batches"}
        sample = {**step.expect.fields, "events": [{**event, "command": doc}],
                  "schemaWarning": False, "libraryWarning": True}
        rows = json.loads(json.dumps([{"history": plan.name, "sample": sample}], sort_keys=True))
        verdict = [{"history": plan.name, "matched": False}]
        passed = [(plan.name, 1, step)]
        self.assertEqual(target.summarize(rows, [plan], passed, verdict), rows)
        rows[0]["sample"]["events"][0]["command"]["documents"][1]["_id"] = True
        with self.assertRaises(ValueError):
            target.summarize(rows, [plan], passed, verdict)

    def test_no_endpoint_from_program(self):
        plan = next(model.histories())
        step, = plan.steps
        changed = replace(step, request={**step.request, "analysisPort": 12345})
        with self.assertRaises(ValueError):
            target.observe(target.vault_build.ADAPTER, 0, replace(plan, steps=(changed,)))
