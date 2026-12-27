"""Two C clients and one immutable decision about strict admission."""

from dataclasses import replace
import unittest

import contract
import run
from mongo80 import api_exclusions, api_primary as primary, owners, replica, routing, stable, stable_client
from mongo80.terms import Long, Violation, check, same_pattern


class PrimaryAPITests(unittest.TestCase):
    def test_same_router_independent_declarations(self):
        plans = list(primary.histories())
        self.assertEqual(len(plans), 4)
        for p in plans:
            cfg, observer, metadata, setup, again, old, move, read, control, end = p.steps
            self.assertEqual(p.profile, replica.SHARDS)
            self.assertEqual(observer.request, {"api": "mongoc_client_new", "clientSlot": 1})
            self.assertEqual(set(metadata.expect.fields["reply"].fields["commands"].fields),
                             {"movePrimary", "enableSharding"})
            self.assertEqual(setup.request["command"], again.request["command"])
            self.assertEqual(control.request["command"], move.request["command"])
            self.assertTrue(same_pattern(old.request, read.request) and same_pattern(read.request, end.request))
            declared = cfg.request["serverApi"]
            for step in (metadata, setup, again, old, move, read, control, end):
                app = step in (again, move)
                self.assertEqual(step.request.get("clientSlot"), None if app else 1)
                self.assertFalse(set(stable.API_KEYS).intersection(step.request["command"]))
                api = stable_client.api_fields(declared if app else None)
                predictions = [step.expect] + ([step.review.expect] if hasattr(step, "review") else [])
                for result in predictions:
                    event, = result.fields["events"]
                    command = event["command"]
                    self.assertTrue(same_pattern({k: command.fields[k] for k in api.fields}, api.fields))
                    self.assertTrue(set(api.absent) <= set(command.absent))
            for step in (again, move):
                self.assertIs(step.expect.fields["success"], not declared.get("strict"))
                if declared.get("strict"):
                    self.assertEqual(step.expect.fields["error"].fields["code"], 323)
            if declared.get("strict"):
                self.assertTrue(same_pattern(old.expect, read.expect))
                self.assertTrue(same_pattern(end.expect, read.review.expect))
            else:
                self.assertTrue(same_pattern(end.expect, read.expect))
                self.assertFalse(hasattr(move, "review"))

    def test_execution_and_refusal_use_the_same_c_event(self):
        p = primary.program("strict", {"strict": True})
        move = p.steps[6]
        command = dict(move.request["command"], **stable.STRICT)
        event = {"name": "movePrimary", "database": "admin", "command": command}
        good = {"success": True, "events": [event], "reply": {"ok": 1}}
        bad = {"success": False, "events": [event], "error": {"domain": "server", "code": 323, "message": "denied"},
               "reply": {"ok": 0, "code": 323, "codeName": "APIStrictError", "errmsg": "denied"}}
        for expect, hit, miss in ((move.expect, bad, good), (move.review.expect, good, bad)):
            check(expect, hit, {})
            with self.assertRaises(Violation):
                check(expect, miss, {})
            with self.assertRaises(Violation):
                check(expect, dict(hit, events=[dict(event, command=move.request["command"])]), {})

    def test_wire_owner_disambiguates_before_the_control(self):
        _, old, strict, read, control, final = api_exclusions.primary().steps
        self.assertTrue(same_pattern(strict.review.expect, control.expect))
        self.assertTrue(same_pattern(read.review.expect, final.expect))
        db = control.request["movePrimary"]
        for owner, expected, other in ((routing.SHARD, read.expect, read.review.expect),
                                       (owners.SHARD, read.review.expect, read.expect)):
            body = {"ok": 1, "cursor": {"id": Long(0), "ns": "config.databases",
                                        "firstBatch": [{"_id": db, "primary": owner}]}}
            check(expected, body, {})
            with self.assertRaises(Violation):
                check(other, body, {})

    def test_only_registered_clients_can_use_the_observer_and_continue(self):
        p = primary.program("strict", {"strict": True})
        self.assertEqual([i for i in range(1, 11) if run.independent_tail(p, i)], [7, 8])
        for i, key, value in ((1, "clientSlot", True), (6, "clientSlot", 1),
                              (7, "database", "admin"), (8, "command", {"movePrimary": "other", "to": "east"})):
            step = p.steps[i]
            bad = replace(step, request={**step.request, key: value})
            altered = replace(p, steps=(*p.steps[:i], bad, *p.steps[i + 1:]))
            self.assertFalse(primary.registered(altered))
            self.assertFalse(run.independent_tail(altered, 7))
            with self.assertRaisesRegex(ValueError, "two-shard"):
                contract.validate([altered], contract.rulebook(), "client")
