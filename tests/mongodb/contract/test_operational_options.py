from dataclasses import replace
from pathlib import Path
import unittest
from unittest.mock import Mock, patch

import certificate_target
import contract
from mongo80 import certificates, operational_options as op, replica, rotation, search_service
from mongo80.terms import ProcessExit, Ref, Violation, check


class OperationalOptions(unittest.TestCase):
    def test_one_option_at_a_time(self):
        names = set()
        for plan in op.histories():
            for i, step in enumerate(plan.steps):
                if not {"api.strict", "wc.unsupported"}.intersection(step.rules):
                    continue
                strict = "api.strict" in step.rules
                self.assertEqual(step.expect.fields["code"].value, 323 if strict else 72)
                self.assertEqual(set(step.expect.absent), {"writeErrors", "writeConcernError"})
                option = {"apiVersion": "1", "apiStrict": True} if strict else {"writeConcern": {"w": 1}}
                for k, v in option.items():
                    self.assertEqual(step.request[k], v)
                if step.command != "cleanupReshardCollection":
                    self.assertTrue(any(s.command == step.command and s.request ==
                                        {k: v for k, v in step.request.items() if k not in option}
                                        for s in plan.steps[i + 1:]), step.command)
                names.add(step.command)
        self.assertEqual(len(names), 16)

    def test_search_admission_cannot_consume_an_upstream_reply(self):
        setup = op.search().steps[2:]
        for start in range(0, len(setup), 3):
            api, wc, accepted = setup[start:start + 3]
            for step in (api, wc):
                self.assertIs(type(step), search_service.Exchange)
                self.assertEqual(step.peer, ())
            self.assertEqual(len(accepted.peer), 1)

    def test_preflight_rejections_do_not_replace_the_leaf(self):
        deployment = Mock(profile=replica.CERTS, data=Path("unused"))
        for i in (1, 4):
            step = op.reload().steps[i]
            with patch("certificate_target.wire.exchange") as exchange:
                certificate_target.perform(deployment, None, i, step, {})
                exchange.assert_called_once_with(None, i, step, {})
                changed = replace(step, request={**step.request, "message": "not registered"})
                with self.assertRaisesRegex(ValueError, "TLS file action"):
                    certificate_target.perform(deployment, None, i, changed, {})
        before, held, retained = [op.reload().steps[i] for i in (0, 2, 3)]
        for step in (before, held, retained):
            certificates.peer(step, b"old", b"old", b"new")
            with self.assertRaises(Violation):
                certificates.peer(step, b"new", b"old", b"new")

    def test_shutdown_and_rotation_keep_a_live_control(self):
        live, strict, again, wc, final, stop = op.stop().steps
        self.assertEqual(live, again)
        self.assertEqual(live, final)
        self.assertIs(type(stop.expect), ProcessExit)
        for step in (strict, wc):
            with self.assertRaises(Violation):
                check(step.expect, {"ok": 1}, {})
        original = rotation.Snapshot({rotation.ACTIVE: rotation.Log(42, b"log")}, 1)
        changed = rotation.Snapshot({rotation.ACTIVE: rotation.Log(99, b"log")}, 2)
        for step in op.rotate().steps[:2]:
            rotation.verify(step, original, original)
            with self.assertRaises(Violation):
                rotation.verify(step, original, changed)

    def test_rejected_interrupts_must_leave_the_same_write_available(self):
        plan = op.cancel()
        index, = [i for i, s in enumerate(plan.steps) if s.start_before]
        self.assertEqual(index - plan.steps[index].start_before, 2)
        first, check1, second, check2, final = plan.steps[index - 5:index]
        self.assertIsInstance(final.request["op"], Ref)
        for step in (first, second):
            self.assertEqual(step.request["op"], final.request["op"])
        self.assertEqual(check1, check2)
        self.assertIn("interrupt.active", check1.rules)
        for unsafe in (replace(first, request={**first.request, "op": 1}), replace(first, flags=1)):
            broken = tuple(unsafe if s is first else s for s in plan.steps)
            with self.assertRaisesRegex(ValueError, "private interruption"):
                contract.validate([replace(plan, steps=broken)], contract.rulebook())
