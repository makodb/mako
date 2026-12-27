from dataclasses import replace
import struct
import unittest

import contract
import session_support_target as target
import wire
from mongo80 import session_support as model
from mongo80.terms import Long, Violation, check


class SessionSupport(unittest.TestCase):
    def test_control_and_timeout_variants_isolate_one_bson_field(self):
        command = wire.frame(91, {"hello": 1, "$db": "admin"})
        for legacy in (True, False):
            fields = {"isWritablePrimary": True, model.TIMEOUT: 30, "connectionId": Long(83),
                      "maxWireVersion": 25, "ok": 1.0}
            reply = wire.answer(command, 105, fields, greeting=legacy)
            if legacy:
                reply = reply[:16] + struct.pack("<I", 8) + reply[20:]
            self.assertEqual(target.transform(reply, 91, "present"), reply)
            parse = wire.query_reply if legacy else wire.reply
            for mode in ("absent", "null"):
                changed = target.transform(reply, 91, mode)
                self.assertEqual(changed[4:20], reply[4:20])
                expected = dict(fields)
                if mode == "absent":
                    del expected[model.TIMEOUT]
                else:
                    expected[model.TIMEOUT] = None
                self.assertEqual(parse(changed, 91), expected)
                with self.assertRaises(Violation):
                    target.transform(changed, 91, mode)
            with self.assertRaises(Violation):
                target.transform(reply, 90, "null")

    def test_no_handle_is_no_read_or_write(self):
        plans = contract.compile_plans(model.SUITE)
        self.assertEqual(plans, list(model.histories()))
        direct, absent, null = plans
        self.assertEqual(model.condition(direct), "present")
        for plan in (absent, null):
            final = plan.steps[-1]
            self.assertEqual(final.review.rule, model.RELEASE)
            result = {"events": [], "success": False,
                      "error": {"sessionFailure": True, "message": "Server does not support sessions"}}
            check(final.review.expect, result, {})
            with self.assertRaises(Violation):
                check(final.expect, result, {})
            issue = {"success": False, "error": {"message": "sessions not supported"}}
            good = {"events": [], "success": True, "read": issue, "write": issue}
            check(final.expect, good, {})
            with self.assertRaises(Violation):
                check(final.review.expect, good, {})
            with self.assertRaises(Violation):
                check(final.review.expect, dict(result, read=issue), {})
            with self.assertRaises((Violation, ValueError)):
                model.condition(replace(plan, steps=plan.steps[:-1]))
