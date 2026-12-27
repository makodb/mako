from collections import Counter
from copy import deepcopy
from dataclasses import replace
from types import SimpleNamespace
import unittest

import balanced_target
import obligations
import published_balance as audit
import run
import sources
import unified
from mongo80 import lb_programs as lb
from mongo80.terms import Long, Violation, check


class PublishedBalanceTests(unittest.TestCase):
    def test_all_ordered_assertions_without_the_skipped_connection_file(self):
        rows = [(row, entry) for row, entry in zip(sources.rows("unified"), sources.rows("assertions"), strict=True)
                if row["suite"] in audit.FILES]
        self.assertEqual(len(rows), 36)
        self.assertEqual(Counter(s["status"] for _, e in rows for s in e["sites"]), {"modeled": 487, "ignored": 1})
        self.assertEqual(sum(len(e["sites"]) for _, e in rows), 488)
        for row, entry in rows:
            plan = audit.linked(row)
            obligations.check_case(row, entry)
            self.assertEqual("disable" in plan.steps[0].request,
                             any(s.get("serverHistory") == plan.name for s in entry["sites"]))
            with self.assertRaises(ValueError):
                unified.validate_links([row], {plan.name: "router"}, set())
            with self.assertRaises(ValueError):
                audit.linked({**row, "ordinary": ["sharded"]})
            foreign = dict(entry["sites"][-1], path="/tests/9000/operations/0")
            with self.assertRaises(ValueError):
                audit.disposition(row, foreign)
        self.assertNotIn("load_balancers/lb-connection-establishment.json", audit.FILES)

    def test_secure_profile_and_program_are_both_required(self):
        plans = run.selected(lb.SUITE, None)
        groups = list(run.deployments(plans))
        self.assertEqual(len(groups), 36)
        self.assertEqual({p.name for p in plans}, {p.name for _, group in groups for p in group})
        secure = lb.program(*lb.SECURE)
        self.assertEqual([(key, group) for key, group in groups if key == lb.AUTH],
                         [(lb.AUTH, [lb.bootstrap(), secure])])
        self.assertEqual(run.selected(lb.SUITE, secure.name), [lb.bootstrap(), secure])
        with self.assertRaises(ValueError):
            list(run.deployment_groups([lb.bootstrap(), replace(secure, profile=lb.PROFILE)]))
        changed = deepcopy(secure)
        changed.steps[0].request["operations"][0]["arguments"]["failPoint"]["mode"]["times"] = True
        with self.assertRaisesRegex(ValueError, "unregistered"):
            list(run.deployment_groups([lb.bootstrap(), changed]))

    def test_error_predicate_keeps_server_codes_labels_and_message(self):
        step, = lb.program(lb.TXN, 3).steps
        label = step.expect["results"][2]
        example = {"success": False, "code": 51, "transient": False}
        check(label, example, {})
        for invalid in (dict(example, transient=True), dict(example, code=24), {"success": False}):
            with self.assertRaises(Violation):
                check(label, invalid, {})
        wait = lb.program(lb.QUEUE, 0).steps[0].expect["results"][-1]
        fragment = lb.template(lb.QUEUE, 0)[0][-1]["expectError"]["errorContains"]
        timeout = {"success": False, "client": True, "message": fragment.casefold()}
        check(wait, timeout, {})
        for invalid in (dict(timeout, client=False), dict(timeout, message=fragment.replace("1", "0").casefold())):
            with self.assertRaises(Violation):
                check(wait, invalid, {})

    def test_cursor_and_service_fields_are_independent_of_channel_counts(self):
        cmd, cmap = lb.program(lb.MONITOR, 2).steps[0].expect["events"]
        match = [{"commandStartedEvent": {"commandName": "find", "hasServiceId": True}},
                 {"commandFailedEvent": {"commandName": "find", "hasServiceId": True}}]
        check(cmd, match, {})
        for altered in (match[::-1], match[:1], [*match, match[-1]]):
            with self.assertRaises(Violation):
                check(cmd, altered, {})
        with self.assertRaises(Violation):
            check(cmap, [{"poolClearedEvent": {"hasServiceId": False}}], {})
        reply = lb.program(lb.CURSOR, 1).steps[0].expect["events"][0][1]
        cursor = {"id": Long(23), "firstBatch": [{"_id": 1}], "ns": "x.y"}
        def event(doc):
            return {"commandSucceededEvent": {"commandName": "find", "reply": {"cursor": doc, "ok": 1}}}
        check(reply, event(cursor), {})
        for item in (dict(cursor, id=23), dict(cursor, ns=1), dict(cursor, firstBatch={}), dict(cursor, extra=1)):
            with self.assertRaises(Violation):
                check(reply, event(item), {})

    def test_order_diagnostic_requires_all_remaining_observations(self):
        plan = lb.program(*lb.SECURE)
        events = [{"connectionCreatedEvent": {}}, {"connectionClosedEvent": {"reason": "error"}},
                  {"connectionCheckOutFailedEvent": {"reason": "connectionError"}},
                  {"poolClearedEvent": {"hasServiceId": True}}]
        observed = {"authenticated": True, "disabled": True, "faults": 1,
                    "results": [{"success": True}, {"success": False, "client": True}], "events": [events]}
        with self.assertRaises(balanced_target.LateClear):
            balanced_target.verify(plan, observed)
        with self.assertRaises(Violation) as failure:
            balanced_target.verify(plan, dict(observed, faults=0))
        self.assertIs(type(failure.exception), Violation)
        events.insert(1, events.pop())
        balanced_target.verify(plan, observed)

    def test_pinned_count_tracks_connection_identity_and_session_reuse(self):
        log = balanced_target.Recording(["connectionCheckedOutEvent"])
        conn = SimpleNamespace(connection_id=5)
        log.connection("connectionCheckedOutEvent", conn)
        self.assertEqual(log.count(), 1)
        self.assertEqual(log.events("cmap"), [{"connectionCheckedOutEvent": {}}])
        log.connection("connectionCheckedInEvent", conn)
        self.assertEqual(log.count(), 0)
        log.sessions.extend([None, None])
        self.assertFalse(log.same_session())
        log.sessions.extend([{"id": 1}, {"id": 2}])
        self.assertFalse(log.same_session())
        log.sessions.append({"id": 2})
        self.assertTrue(log.same_session())
        log.connection("connectionCheckedInEvent", conn)
        with self.assertRaises(Violation):
            log.count()
