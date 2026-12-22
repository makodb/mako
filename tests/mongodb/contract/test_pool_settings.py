from dataclasses import replace
import socket
import unittest
from unittest.mock import patch

import contract
import driver
from mongo80 import pool_settings as model
from mongo80.terms import Long, Unsupported, Violation, check


class BorrowerSettingsTests(unittest.TestCase):
    def test_expansion_and_reuse_while_other_clients_remain_out(self):
        plan = model.capacity(1, 3)
        attempts = [(s.request["poolSlot"], s.expect.fields["success"]) for s in plan.steps
                    if s.request["api"].endswith("_try_pop")]
        self.assertEqual(attempts, [(1, True), (2, False), (2, True), (3, True), (4, False),
                                    (1, True), (4, False)])
        denied = next(s for s in plan.steps if s.request.get("poolSlot") and not s.expect.fields["success"])
        with self.assertRaises(Violation):
            check(denied.expect, {"success": True, "events": [], "logs": []}, {})

    def test_only_return_live_borrowers_and_never_destroy_with_a_loan(self):
        pool = model.Pool()
        with self.assertRaises(Unsupported):
            pool.maximum(True)
        pool.maximum(1)
        pool.take(1)
        pool.take(2)
        for bad in (lambda: pool.take(1), lambda: pool.take(True), lambda: pool.release(2),
                    lambda: pool.finish("invalid")):
            with self.assertRaises(Unsupported):
                bad()
        pool.release(1)
        with self.assertRaises(Unsupported):
            pool.release(1)
        with self.assertRaises(Unsupported):
            pool.ping()

    def test_distinct_api_errors_and_preserved_declaration(self):
        for config in (None, {"version": "1", "strict": False}):
            plan = model.declaration("test", config)
            for step in plan.steps:
                if step.rules == (model.API,) and not step.expect.fields["success"]:
                    issue = {"tooLate": config is None, "alreadySet": config is not None, "message": "failed"}
                    fields = {"success": False, "events": [], "logs": [], "error": issue}
                    check(step.expect, fields, {})
                    issue.update(tooLate=not issue["tooLate"], alreadySet=not issue["alreadySet"])
                    with self.assertRaises(Violation):
                        check(step.expect, fields, {})
                if step.command == "ping":
                    command = {"ping": 1}
                    if config:
                        command.update(apiVersion="1", apiStrict=False)
                    started = {"operationId": Long(1), "command": command, "name": "ping", "database": "admin"}
                    fields = {"success": True, "events": [started], "logs": [], "reply": {"ok": 1}}
                    check(step.expect, fields, {})
                    command["apiStrict"] = True
                    with self.assertRaises(Violation):
                        check(step.expect, fields, {})

    def test_idle_pool_never_connects(self):
        def attempt(binary, port, plan):
            with socket.create_connection(("127.0.0.1", port), timeout=2):
                return []
        with patch.object(driver, "invoke", side_effect=attempt):
            with self.assertRaisesRegex(Violation, "attempted to connect"):
                driver.observe(None, None, model.metadata(borrow=False))

    def test_slot_types_and_schedule_are_checked_before_dispatch(self):
        plan = model.capacity(1, 1)
        for port in (0, 65536, (1234, 1235)):
            with self.assertRaisesRegex(ValueError, "private port"):
                driver.connection_string(port, plan, None)
        step = next(s for s in plan.steps if s.request.get("poolSlot") == 1)
        for slot in (True, 1.0, Long(1), 4):
            edited = replace(step, request={**step.request, "poolSlot": slot})
            changed = replace(plan, steps=tuple(edited if s is step else s for s in plan.steps))
            with self.assertRaisesRegex(ValueError, "unreviewed"):
                driver.connection_string(1234, changed, None)
            with self.assertRaisesRegex(ValueError, "unreviewed"):
                contract.validate([changed], contract.rulebook(), layer="client")
