"""Test the three published command failures without assuming CMAP support in libmongoc."""

from copy import deepcopy
from dataclasses import replace
import unittest

import driver
from mongo80 import balanced_cursor_faults as faults, lb_programs
from mongo80.terms import Long, ObjectId, Violation, check
import run


class Failures(unittest.TestCase):
    def test_faults_are_registered_and_counted_once(self):
        for name, plan in zip(faults.CASES, faults.histories(), strict=True):
            self.assertTrue(faults.registered(plan))
            on, off = [s for s in plan.steps if faults.CONTROL in s.rules]
            self.assertEqual(on.request["command"], lb_programs.operations()[name]["arguments"]["failPoint"])
            self.assertEqual(off.request["command"], lb_programs.OFF)
            env = {}
            def result(n):
                return {"success": True, "events": [], "reply": {"ok": 1, "count": n}}
            check(on.expect, result(3), env)
            check(off.expect, result(Long(4)), env)
            for bad in (True, 3, 5, -1):
                with self.assertRaises(Violation):
                    check(off.expect, result(bad), env)
            changed = deepcopy(plan)
            changed.steps[1].request["command"]["mode"]["times"] = 2
            self.assertFalse(faults.registered(changed))
            with self.assertRaises(ValueError):
                driver.connection_string(32221, changed, None)
            for suffix in (plan.steps[1:], plan.steps[:-1]):
                self.assertFalse(faults.registered(replace(plan, steps=suffix)))
        with self.assertRaises(ValueError):
            faults.program("dropFind")

    def test_cursor_release_depends_on_whether_the_socket_survived(self):
        for name, plan in zip(faults.CASES, faults.histories(), strict=True):
            losing = name != "rejectMore"
            issued = [s.command for s in plan.steps if s.command in ("getMore", "killCursors")]
            expected = {"dropMore": ["getMore"], "dropKill": ["killCursors"],
                        "rejectMore": ["getMore", "killCursors"]}
            self.assertEqual(issued, expected[name])
            release, = [s for s in plan.steps if s.request["api"] == "mongoc_cursor_destroy"]
            self.assertEqual(len(release.expect.fields["callbacks"]), 0 if name == "dropMore" else 2)
            i, = [i for i, s in enumerate(plan.steps, 1) if {faults.DROP, faults.REJECT}.intersection(s.rules)]
            self.assertTrue(run.independent_tail(plan, i))
            self.assertFalse(run.independent_tail(plan, 2))
            self.assertFalse(run.independent_tail(replace(plan, steps=plan.steps[:-1]), i))
            call = plan.steps[i - 1]
            started, failed = call.expect.fields["callbacks"]
            self.assertEqual((started["phase"], failed["phase"]), ("started", "failed"))
            self.assertEqual(call.command, issued[0])
            error = failed["calls"]["mongoc_apm_command_failed_get_error"]
            issue = {"domain": "other" if losing else "server", "code": 7, "message": "failure"}
            check(error, issue, {})
            for bad in ({"domain": "wrong"}, {"code": 0}, {"message": ""}):
                with self.assertRaises(Violation):
                    check(error, {**issue, **bad}, {})
            reply = failed["calls"]["mongoc_apm_command_failed_get_reply"]
            check(reply, {} if losing else {"ok": 0, "code": 7, "errmsg": "failure"}, {})
            with self.assertRaises(Violation):
                check(reply, {"ok": 1}, {})

    def test_after_one_loss_only_the_physical_connection_changes(self):
        for name, plan in zip(faults.CASES, faults.histories(), strict=True):
            request, response = plan.steps[-3].expect.fields["callbacks"]
            start = "mongoc_apm_command_started_get_"
            end = "mongoc_apm_command_succeeded_get_"
            old = Long(51)
            new = Long(52) if name != "rejectMore" else old
            service = ObjectId(bytes(range(12)))
            env = {"connection": old, "server": Long(4), "pinnedService": service}
            for event, prefix in ((request, start), (response, end)):
                conn = event["calls"][prefix + "server_connection_id_int64"]
                check(conn, new, env)
                with self.assertRaises(Violation):
                    check(conn, old if old != new else Long(52), env.copy())
                for field, value in (("server_id", Long(4)), ("service_id", service)):
                    predicate = event["calls"][prefix + field]
                    check(predicate, value, env)
                    with self.assertRaises(Violation):
                        check(predicate, None, env)
