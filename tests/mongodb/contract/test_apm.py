from dataclasses import replace
import unittest

import contract
import sources
from mongo80 import apm
from mongo80.terms import Kind, Long, Ref, SameInteger, Violation, check


def sample(phase, **changes):
    values = {"context": True, "command_name": "ping", "database_name": "versioned-api-tests",
              "host": True, "service_id": None, "request_id": Long(7), "operation_id": Long(91),
              "server_id": Long(1), "server_connection_id_int64": Long(10)}
    if phase == "started":
        values["command"] = {"ping": 1, "apiVersion": "1", "apiStrict": True}
    else:
        values.update(duration=Long(2), reply={"ok": 1.0})
    values.update(changes)
    return {"phase": phase, "calls": {"mongoc_apm_command_" + phase + "_get_" + key: value
                                      for key, value in values.items()}}


class ApmTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.plans = contract.compile_plans("apm")

    def test_callbacks_cover_public_command_getters_and_only_those(self):
        calls = [api for p in self.plans for s in p.steps for api in apm.getters(s)]
        public = {r["name"] for r in sources.rows("functions") if r["name"].startswith("mongoc_apm_command_")}
        self.assertEqual(set(calls), public)
        self.assertEqual(len(public), 33)
        self.assertEqual(len(calls), 148)

    def test_release_source_table_before_first_command_and_clear_before_last(self):
        for plan in self.plans:
            calls = [s.request["api"] for s in plan.steps]
            self.assertEqual(calls[calls.index(apm.NEW):calls.index(apm.FREE) + 1],
                             [apm.NEW, *apm.HOOKS, apm.INSTALL, apm.FREE])
            self.assertLess(calls.index(apm.FREE), calls.index("mongoc_database_command_simple"))
            clear, ping = plan.steps[-2:]
            self.assertEqual(clear.request, {"api": apm.INSTALL, "clear": True})
            self.assertEqual(ping.expect.fields["callbacks"], [])
            self.assertEqual(ping.expect.fields["events"], [])
            with self.assertRaisesRegex(ValueError, "callback lifetime"):
                contract.validate([replace(plan, steps=plan.steps[:-2] + (ping,))], contract.rulebook(), "client")

    def test_correlate_callback_fields_and_order(self):
        ping, = (s for s in self.plans[1].steps if s.command == "ping" and "client.apm_pair" in s.rules)
        expected = ping.expect.fields["callbacks"]
        env = {"server": Long(1), "connection": Long(10)}
        a, b = sample("started"), sample("succeeded")
        check(expected, [a, b], env.copy())
        for invalid in ([a], [b, a], [a, b, b], [a, sample("failed")]):
            with self.assertRaises(Violation):
                check(expected, invalid, env.copy())
        for k, value in (("context", False), ("host", False), ("service_id", 1),
                         ("request_id", Long(8)), ("operation_id", Long(92)), ("server_id", Long(2)),
                         ("server_connection_id_int64", Long(11)), ("duration", Long(-1)),
                         ("command_name", "other"), ("database_name", "other")):
            with self.assertRaises(Violation, msg=k):
                check(expected, [a, sample("succeeded", **{k: value})], env.copy())

    def test_same_integer_accepts_width_variation_only(self):
        match = SameInteger(Ref("id", Kind.POSITIVE))
        for a, b in ((Long(4), 4), (4, Long(4))):
            check(match, b, {"id": a})
        for a, b in ((Long(4), 3), (Long(1), True), (True, 1), (Long(4), 4.0), (-1, -1)):
            with self.assertRaises(Violation):
                check(match, b, {"id": a})

    def test_command_failure_is_distinct_from_write_error(self):
        duplicate, = (s for s in self.plans[0].steps if "client.apm_item_error" in s.rules)
        strict, = (s for s in self.plans[1].steps if "client.apm_rejection" in s.rules)
        for call, phase in ((duplicate, "succeeded"), (strict, "failed")):
            self.assertFalse(call.expect.fields["success"])
            first, last = call.expect.fields["callbacks"]
            self.assertEqual(first["phase"], "started")
            self.assertEqual(last["phase"], phase)
            self.assertEqual("mongoc_apm_command_failed_get_error" in last["calls"], phase == "failed")
