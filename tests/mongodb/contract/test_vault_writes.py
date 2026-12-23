from copy import deepcopy
from dataclasses import replace
import unittest

import contract
import driver
from mongo80 import key_vault as v, replica, vault_writes as w
from mongo80.terms import Binary, Bind, Contains, Kind, Long, OneOf, Ref, Violation, check
import obligations
import published_vault_writes as audit
import run
import sources


class VaultWriteTests(unittest.TestCase):
    def setUp(self):
        self.plans = w.histories(sources.rows("vault_keys"))

    def test_source_sites_and_gates(self):
        rows = [(r, e) for r, e in zip(sources.rows("unified"), sources.rows("assertions"), strict=True)
                if audit.selected(r)]
        self.assertEqual(len(rows), 7)
        self.assertEqual(sum(len(e["sites"]) for _, e in rows), 17)
        self.assertCountEqual([(r["history"], audit.profile(r)) for r, _ in rows],
                              [(p.name, p.profile) for p in self.plans])
        for r, e in rows:
            obligations.check_case(r, e)
            with self.assertRaises(ValueError):
                audit.linked(dict(r, gate="ordinary"))
            for s in e["sites"]:
                self.assertEqual(s["status"], "modeled")
                with self.assertRaises(ValueError):
                    audit.disposition(r, dict(s, path="/tests/99/operations/1"))

    def test_bulk_result_pointer_and_counts(self):
        empty, matched = w.inspect(False).expect, w.inspect(True).expect
        base = {"success": True, "events": []}
        check(empty, base, {})
        check(matched, dict(base, reply=w.COUNTS), {})
        for pattern, result in ((empty, dict(base, reply={})), (matched, base),
                                (matched, dict(base, reply=dict(w.COUNTS, nMatched=0))),
                                (matched, dict(base, reply=dict(w.COUNTS, upserted=[{"_id": 1}])))):
            with self.assertRaises(Violation):
                check(pattern, result, {})

    def test_one_activation_for_each_error(self):
        for i, plan in enumerate(self.plans[2:]):
            self.assertEqual(plan.profile, replica.VAULT_FAULTS)
            on, off = [s for s in plan.steps if w.CONTROL in s.rules]
            self.assertEqual(on.request["command"]["data"]["failCommands"], [w.COMMANDS[i]])
            self.assertEqual(off.request["command"], {"configureFailPoint": "failCommand", "mode": "off"})
            env = {}

            def reply(count):
                return {"events": [], "success": True, "reply": {"ok": 1.0, "count": count}}

            check(on.expect, reply(Long(15)), env)
            check(off.expect, reply(Long(16)), env)
            for count in (15, 17, True, 16.0):
                with self.assertRaises(Violation):
                    check(off.expect, reply(count), env)
            stored = plan.steps[-2].expect.fields["reply"].fields["cursor"].fields["firstBatch"]
            self.assertEqual(len(stored.members), [1, 2, 0, 1, 1][i])

    def test_snapshot_choices_check_all_inputs_and_cannot_diverge_on_bindings(self):
        past = Contains({"x": Ref("a", Kind.UUID)})
        present = Contains({"x": Ref("b", Kind.UUID)})
        for choice in (OneOf((past, present)), OneOf((present, past))):
            self.assertCountEqual(list(contract.handles(choice)), [Ref("a", Kind.UUID), Ref("b", Kind.UUID)])
        with self.assertRaises(ValueError):
            list(contract.handles(OneOf((past, Contains({"x": Bind("b", Kind.UUID)})))))

    def test_only_the_unbounded_snapshot_can_return_the_old_image(self):
        plan = self.plans[-1]
        initial = plan.steps[1].request["command"]["documents"][0]
        changed = {k: val for k, val in initial.items() if k != v.NAMES}
        first, primary, marker, committed = [s for s in plan.steps if w.VISIBLE in s.rules]
        self.assertEqual(primary.request["command"]["readConcern"], {"level": "local"})
        self.assertEqual(marker.request["command"]["writeConcern"], {"w": "majority"})
        self.assertNotEqual(marker.request["command"]["insert"], v.COLL)

        def snapshot(*keys):
            return {"ok": 1.0, "cursor": {"id": Long(0), "ns": v.DB + "." + v.COLL, "firstBatch": list(keys)}}

        for step in first, primary, committed:
            reply = step.expect.fields["reply"]
            check(reply, snapshot(changed), {})
            if step is first:
                check(reply, snapshot(initial), {})
            else:
                with self.assertRaises(Violation):
                    check(reply, snapshot(initial), {})
            for wrong in (snapshot(), snapshot(initial, changed), snapshot(dict(changed, keyAltNames=[]))):
                with self.assertRaises(Violation):
                    check(reply, wrong, {})

    def test_no_fault_injection_outside_the_reviewed_replica(self):
        plan = self.plans[-1]
        self.assertEqual(run.selected(v.SUITE, plan.name), [v.bootstrap(replica.VAULT_FAULTS), plan])
        wrong = deepcopy(plan)
        on = next(s for s in wrong.steps if w.CONTROL in s.rules)
        on.request["command"]["mode"]["times"] = True
        for change in (wrong, replace(plan, profile=v.PROFILE), replace(plan, steps=plan.steps[:-3])):
            with self.assertRaises(ValueError):
                driver.connection_string(30129, change, None)
            with self.assertRaises(ValueError):
                list(run.deployments([v.bootstrap(change.profile), change]))

    def test_rewrap_links_the_bytes_sent_and_read(self):
        named = self.plans[1]
        op, = [s for s in named.steps if w.CHANGE in s.rules]
        lookup, update = op.expect.fields["events"]
        self.assertEqual(lookup["command"].fields["filter"], w.NAMED_QUERY)
        item = update["command"].fields["updates"][0].fields
        stored = named.steps[-2].expect.fields["reply"].fields["cursor"].fields["firstBatch"].members[-1]
        self.assertEqual(item["q"], {"_id": stored["_id"]})
        env = {}
        payload = Binary(bytes([5]) * 127)
        check(item["u"]["$set"]["keyMaterial"], payload, env)
        check(stored["keyMaterial"], payload, env)
        with self.assertRaises(Violation):
            check(stored["keyMaterial"], Binary(payload.data[:-1]), env)
