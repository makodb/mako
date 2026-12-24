"""Every literal type has a positive read and a distinct setting lifecycle."""

from dataclasses import replace
import unittest

import contract
import option_evidence
import option_report
import release_inputs
import run
from mongo80 import bson_types, declared_any as cases, idl_inputs, request_metadata
from mongo80.terms import Number, Step, fail, ok, same_pattern


class UnrestrictedDeclarations(unittest.TestCase):
    def test_fixed_type_set_and_rejections_cannot_substitute_for_positive_examples(self):
        samples = list(cases.values())
        self.assertCountEqual([name for name, _ in samples], bson_types.CODES.values())
        for parser in ("IDLAnyType", "Comment"):
            types = {parser: {"kind": "types", "bson": ["any"]}}
            field = {"type": parser}
            audit = release_inputs.RequestAudit(types, contract.handles)
            hits = []
            for i, (name, value) in enumerate(samples, 1):
                step = Step((), {"find": "rows", "comment": value}, ok())
                self.assertIs(idl_inputs.domain(field, value, types, {}), idl_inputs.Form.CHECKED)
                site = {"history": parser, "step": i}
                audit.bind({}, step, site)
                hits.append((step, site))
            data = audit.check("comment", [field], hits)
            self.assertEqual(data["boundary"], "allTypes")
            self.assertEqual(data["bsonTypeExamples"].keys(), set(bson_types.CODES.values()))
            step, site = hits.pop()
            hits.append((replace(step, expect=fail(14)), site))
            self.assertEqual(audit.check("comment", [field], hits)["boundary"], "open")
            self.assertEqual(audit.check("comment", [{**field, "ignore": True}], hits)["boundary"], "ignored")

    def test_manual_types_match_report_names_and_preserve_integer_width(self):
        row = {"type": "any", "path": "comment"}
        for i, (_, value) in enumerate(cases.values(), 1):
            site = {"history": "tags", "step": i, "profile": "replica"}
            option_evidence.positive(row, "accepted", site, {"comment": value})
        self.assertEqual(set(row["bsonTypes"]), option_report.BSON_TYPES)
        self.assertEqual(len(row["bsonTypes"]), 21)
        with self.assertRaisesRegex(ValueError, "unclassified unrestricted"):
            option_evidence.positive(row, "accepted", site, {"comment": 1 << 32})

    def test_ordinary_and_replication_reads(self):
        base = cases.comments("wire")
        self.assertEqual(base.steps[0].request["writeConcern"], {"w": "majority"})
        self.assertNotIn("comment", base.steps[-1].request)
        replica = cases.markers()
        self.assertTrue(same_pattern(replica.steps[1], request_metadata.status()))
        for (_, value), plain, metadata in zip(cases.values(), base.steps[1:-1], replica.steps[2:], strict=True):
            self.assertTrue(same_pattern(plain.request["comment"], value))
            self.assertTrue(same_pattern(metadata.request["$replData"], value))
            self.assertIn("$replData", metadata.expect.fields)
            for step in (plain, metadata):
                self.assertEqual(step.expect.fields["cursor"].fields["firstBatch"], request_metadata.ROWS)

    def test_member_schedule_rejects_change_to_a_different_field(self):
        for plan in cases.members():
            seed, hello, *samples, final = plan.steps
            self.assertIn("internalClient", hello.request)
            self.assertFalse(seed.on_member or final.on_member)
            for (_, value), step in zip(cases.values(), samples, strict=True):
                self.assertTrue(step.on_member)
                self.assertTrue(same_pattern(step.request["querySettings"]["comment"], value))
            changed = replace(samples[0], request={**samples[0].request, "querySettings": {}})
            bad = replace(plan, steps=(seed, hello, changed, *samples[1:], final))
            with self.assertRaisesRegex(ValueError, "invalid forwarded option"):
                contract.validate([bad], {})

    def test_settings_keep_type_and_value_through_installation_and_inventory(self):
        for tag, value in cases.values():
            plan = cases.catalog("wire", tag, value)
            before, creation, listing, read, remove, after = plan.steps[2:]
            self.assertEqual(before.expect.fields["cursor"].fields["firstBatch"], [])
            self.assertTrue(same_pattern(before, after))
            row, = listing.expect.fields["cursor"].fields["firstBatch"]
            for settings in (creation.request["settings"], creation.expect.fields["settings"], row.fields["settings"]):
                self.assertTrue(same_pattern(settings["comment"], value))
            self.assertEqual(read.expect.fields["ok"], Number(1))
            self.assertEqual(remove.command, "removeQuerySettings")
            self.assertFalse(run.independent_tail(plan, 4))

    def test_preserve_each_tag_in_the_c_monitor(self):
        plan, *others = cases.histories(driver=True)
        for (_, value), read, install in zip(cases.values(), plan.steps[1:-1], others, strict=True):
            for call, path in ((read, "comment"), (install.steps[3], "settings.comment")):
                event, = call.expect.fields["events"]
                for cmd in (call.request["command"], event["command"].fields):
                    actual, = release_inputs.occurrences(cmd, path)
                    self.assertTrue(same_pattern(actual, value))
