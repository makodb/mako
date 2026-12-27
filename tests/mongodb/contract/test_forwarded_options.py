from dataclasses import replace
import unittest

import contract

from mongo80 import forwarded_options as opts, replica
from mongo80.terms import Millis, Timestamp, Unsupported, Violation, check


class ForwardedOptions(unittest.TestCase):
    def test_unreviewed_member_commands_are_rejected(self):
        plan = opts.runtime("update")
        head, greeting, command, tail = plan.steps
        changed = replace(command, request={**command.request, "upsert": True})
        with self.assertRaisesRegex(ValueError, "forwarded option schedule"):
            contract.validate([replace(plan, steps=(head, greeting, changed, tail))], contract.rulebook())

    def test_member_metadata_stays_on_the_private_socket(self):
        for plan in opts.histories():
            self.assertEqual(plan.profile, replica.ROUTER)
            seed, greeting, *commands, read = plan.steps
            self.assertFalse(seed.on_member or read.on_member)
            self.assertTrue(greeting.on_member)
            self.assertIn("internalClient", greeting.request)
            probes = [s for s in commands if not s.on_member]
            if commands[-1].command in ("update", "delete", "findAndModify"):
                self.assertEqual(probes, [opts.read(commands[-1].request["$db"], opts.DOCS)])
                self.assertEqual(commands[-2], probes[0])
            else:
                self.assertEqual(probes, [])
            self.assertEqual(read.command, "find")
            for s in commands:
                if not s.on_member:
                    continue
                read_op = s.command in ("find", "aggregate", "distinct")
                self.assertEqual("readConcern" in s.request, read_op)
                self.assertEqual("writeConcern" in s.request, not read_op or s.command == "aggregate")

    def test_legacy_values_retain_type_and_scope(self):
        for op in ("update", "findAndModify"):
            _, _, write, read = opts.runtime(op).steps
            self.assertEqual(write.request["runtimeConstants"]["localNow"], opts.NOW)
            first, second = read.expect.fields["cursor"].fields["firstBatch"]
            self.assertEqual(second, opts.DOCS[1])
            for corruption in ({"ts": Millis(opts.NOW.value)}, {"now": Timestamp(opts.CLOCK.value)},
                               {"tag": "absent"}):
                with self.assertRaises(Violation):
                    check(first, {**first, **corruption}, {})
        with self.assertRaises(Unsupported):
            opts.runtime("insert")

    def test_same_bad_hint_without_settings_must_fail(self):
        for op in ("aggregate", "find"):
            _, _, _, with_options, bare, _ = opts.settings(op).steps
            command = dict(with_options.request)
            settings = command.pop("querySettings")
            self.assertFalse(settings["reject"])
            self.assertEqual(command, bare.request)
            self.assertEqual(bare.expect.fields["code"].value, 2)
            self.assertEqual(with_options.expect.fields["ok"].value, 1)
