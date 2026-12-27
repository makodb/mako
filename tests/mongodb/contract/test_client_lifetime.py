from dataclasses import replace
from uuid import uuid4
import unittest

import contract
import run
from mongo80 import client_lifetime as model, descriptions, replica
from mongo80.terms import Binary, Long, Violation, check


def identity():
    return Binary(uuid4().bytes, 4)


def monitoring(verb, fields):
    return {"name": verb, "database": "admin", "command": {verb: 1, **fields}}


def ping(key):
    return {"success": True, "reply": {"ok": 1},
            "events": [monitoring("ping", {"lsid": {"id": key}})]}


class ClientLifetime(unittest.TestCase):
    def test_profiles_and_targets(self):
        plans = run.selected(model.SUITE, None)
        cases = model.histories()
        self.assertEqual(len(cases), 9)
        self.assertTrue(all(p in plans for p in cases))
        for profile in descriptions.PROFILES:
            selected = model.selected(profile)
            self.assertIn(selected, cases)
            release, command = selected.steps[-2:]
            self.assertEqual(release.request["api"], descriptions.APIS["destroy"])
            env = {descriptions.IDENTITY.name: Long(81)}
            event = monitoring("ping", {})
            result = {"success": True, "events": [event], "reply": {"ok": 1}}
            for wrong in (None, Long(0), Long(82)):
                if wrong is not None:
                    event["server"] = wrong
                with self.assertRaises(Violation):
                    check(command.expect, result, env)
            event["server"] = Long(81)
            check(command.expect, result, env)

    def test_client_destruction_ends_only_the_current_generation(self):
        for mode in model.MODES:
            plan = model.session(mode, "replica")
            old, new = identity(), identity()
            env = {}
            check(plan.steps[1].expect, {"lsid": {"id": old}, "success": True, "events": []}, env)
            check(plan.steps[2].expect, ping(old), env)
            if mode == "invalidate":
                reset, fresh, stale, free = plan.steps[3:7]
                for local in (reset, free):
                    check(local.expect, {"success": True, "events": []}, env)
                with self.assertRaises(Violation):
                    check(fresh.expect, ping(old), env)
                check(fresh.expect, ping(new), env)
                failure = {"success": False, "events": [], "error": {
                    "domain": "command", "invalidArgument": True, "message": "Invalid sessionId"}}
                check(stale.expect, failure, env)
                with self.assertRaises(Violation):
                    check(stale.expect, {**failure, "events": ping(old)["events"]}, env)
            end = plan.steps[-1]
            self.assertEqual(end.request["api"], "mongoc_client_destroy")
            expected = {"release": (old,), "clear": (), "invalidate": (new,)}[mode]
            for ids in ((), (old,), (new,), (old, new)):
                events = [monitoring("endSessions", {"endSessions": [{"id": value} for value in ids]})] if ids else []
                result = {"success": True, "events": events}
                if ids == expected:
                    check(end.expect, result, env)
                else:
                    with self.assertRaises(Violation):
                        check(end.expect, result, env)

    def test_handshake_owns_an_independent_handle(self):
        for plan in descriptions.clients():
            at, = [i for i, s in enumerate(plan.steps) if s.request["api"] == descriptions.APIS["handshake"]]
            calls = [s.request["api"] for s in plan.steps[at-1:at+6]]
            self.assertEqual(calls, [descriptions.APIS[k] for k in
                             ("destroy", "handshake", "id", "host", "type", "hello_response", "destroy")])
            self.assertTrue(all(s.expect.fields["events"] == [] for s in plan.steps[at:at+6]))

    def test_admission_rejects_after_close_and_unowned_server_ids(self):
        selected = model.selected("standalone")
        stale = model.session("invalidate", replica.ROUTER)
        for bad in (replace(selected, steps=selected.steps[1:]),
                    replace(stale, steps=stale.steps + stale.steps[:1]),
                    replace(stale, steps=stale.steps[:3] + stale.steps[4:])):
            with self.assertRaisesRegex(ValueError, "lifetime"):
                contract.validate([bad], contract.rulebook(), "client")
