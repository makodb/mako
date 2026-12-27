from copy import deepcopy
import unittest

import contract
import driver
import loss
import sources
from mongo80 import server_watch, watch_resume as model
from mongo80.terms import Contains, Long, Ref, Unsupported, Violation, check


class WatchResume(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = {(r["suite"], r["testIndex"]): r for r in sources.rows("watch_resume")}
        cls.cases = {k: model.compile_program(r) for k, r in cls.rows.items()}

    def test_version_and_label_gate_do_not_use_the_old_numeric_list(self):
        self.assertNotIn((model.LABELS, 12), self.rows)
        labeled = model.action(self.rows[model.LABELS, 0]["fault"])
        other = model.action(self.rows[model.LABELS, 17]["fault"])
        self.assertEqual(labeled["error"]["code"], other["error"]["code"])
        self.assertTrue(model.resumable(labeled))
        self.assertFalse(model.resumable(other))
        self.assertFalse(model.resumable({"error": {"code": 50}}))
        for key in ((model.LABELS, 16), (model.ALLOW, 0), (model.ALLOW, 17)):
            self.assertTrue(model.resumable(model.action(self.rows[key]["fault"])))

    def test_one_attempt_uses_the_cached_position_and_same_session(self):
        for key, (plan, offsets) in self.cases.items():
            if key[0] == model.watch_programs.BASE:
                continue
            call = plan.steps[offsets[2]]
            first = plan.steps[offsets[0]].expect.fields["batches"][0]
            starts = call.expect.fields["events"]
            if model.STOP in call.rules:
                self.assertEqual(len(starts), 1)
                self.assertFalse(call.expect.fields["success"])
                self.assertEqual(plan.steps[offsets[2] + 1].expect.fields["code"],
                                 self.rows[key]["fault"]["data"]["errorCode"])
                continue
            failed, _, resume = starts
            token = first["postBatchResumeToken"]
            self.assertEqual(resume["command"].fields["pipeline"], [{"$changeStream": {"resumeAfter": Ref(token.name)}}])
            self.assertEqual(failed["command"].fields["lsid"], resume["command"].fields["lsid"])
            self.assertEqual(failed["command"].fields["getMore"], Ref(first["id"].name))
            self.assertEqual(call.expect.fields["deliveredBatch"]["count"], 1)

    def test_preserve_all_empty_batches_and_reject_count_mismatch(self):
        entries = [{"name": n} for n in ("getMore", "killCursors", "aggregate", "getMore", "getMore")]
        batches = [{"id": Long(8), "count": count} for count in (0, 0, 1)]
        observed = {"events": entries, "batches": batches}
        driver.watch_batches(observed)
        self.assertEqual(observed["events"], entries[:3])
        self.assertEqual([p["batch"] for p in observed["emptyBatches"]], batches[:-1])
        self.assertEqual(observed["deliveredBatch"], batches[-1])
        with self.assertRaisesRegex(ValueError, "unmatched"):
            driver.watch_batches({"events": entries, "batches": batches[:1]})

    def series(self, first_empty, second_empty, *, native=False):
        plan, offsets = self.cases["", 22]
        opening = plan.steps[offsets[0]]
        coll = opening.request["collection"]
        db = "contract"
        initial, = opening.expect.fields["batches"]
        session = {"id": "reader"}
        token = lambda i: {"t": i}
        env = {initial["postBatchResumeToken"].name: token(0),
               initial["id"].name: Long(1), "reader": session["id"]}
        calls = []
        current = {"events": [], "batches": []}
        for i, empty in enumerate((first_empty, second_empty)):
            more = {"getMore": Long(i + 1), "lsid": session, "maxTimeMS": Long(250),
                    "batchSize": Long(1), "collection": coll}
            resume = {"aggregate": coll, "cursor": {"batchSize": 1}, "lsid": session,
                      "pipeline": [{"$changeStream": {"resumeAfter": token(i)}}]}
            for cmd in (more, resume):
                current["events"].append({"name": next(iter(cmd)), "database": db, "command": cmd})
            current["batches"].append({"id": Long(i + 2), "count": int(not empty),
                                       "ns": db + "." + coll, "postBatchResumeToken": token(i + 1)})
            if not empty:
                calls.append(current)
                current = {"events": [], "batches": []}
        while len(calls) < 3:
            current["events"].append({"name": "getMore", "database": db, "command": {**more, "getMore": Long(3)}})
            current["batches"].append({"id": Long(3), "count": 1, "ns": db + "." + coll,
                                       "postBatchResumeToken": token(len(calls) + 3)})
            calls.append(current)
            current = {"events": [], "batches": []}
        driver.watch_series(calls, None if native else ["close", "close"])
        iterations = offsets[4:]
        if native:
            plan = server_watch.compile_program(self.rows["", 22])
            iterations = [i for i, s in enumerate(plan.steps) if s.request.get("watchSeries")]
        patterns = []
        for i in iterations:
            fields = plan.steps[i].expect.fields
            patterns.append(Contains({k: v for k, v in fields.items() if k not in ("success", "event")}))
        return patterns, calls, env

    def test_server_watch_uses_observed_reopens_without_a_relay(self):
        for a in (True, False):
            for b in (True, False):
                patterns, calls, env = self.series(a, b, native=True)
                self.assertNotIn("watchApplied", calls[-1])
                self.assertEqual(len(calls[-1]["reopens"]), 2)
                check(patterns, calls, dict(env))
                for extra in (True, False):
                    partial = deepcopy(calls)
                    observed = partial[-1]["reopens"]
                    if extra:
                        observed.append(observed[-1])
                    else:
                        observed.pop()
                    with self.assertRaises(Violation):
                        check(patterns, partial, dict(env))

    def test_installed_controls_keep_the_original_client_and_point(self):
        for row in self.rows.values():
            plan = server_watch.compile_program(row)
            self.assertEqual(plan.owner, "globalClient")
            self.assertEqual(sum(s.request["api"] == "mongoc_client_new" for s in plan.steps), 1)
            install, off = [s for s in plan.steps if s.command == "configureFailPoint"]
            self.assertEqual(install.request["command"], row["fault"])
            self.assertEqual(off.request["command"], {"configureFailPoint": row["fault"]["configureFailPoint"],
                                                       "mode": "off"})
            self.assertEqual(install.request["clientSlot"], off.request["clientSlot"])
            self.assertEqual(install.request["clientSlot"], 1)
            self.assertEqual(off.expect.fields["reply"].fields["count"].delta, row["fault"]["mode"]["times"])

    def test_checked_out_resume_needs_its_own_failed_reply_and_label(self):
        codes = []
        for row in self.rows.values():
            if row["fault"]["configureFailPoint"] != "failGetMoreAfterCursorCheckout":
                continue
            plan = server_watch.compile_program(row)
            target, = [s for s in plan.steps if server_watch.CHECKOUT in s.rules]
            self.assertTrue(target.request["observeCheckout"])
            self.assertNotIn("watchFault", target.request)
            self.assertNotIn("watchApplied", target.expect.fields)
            start = target.expect.fields["events"][0]
            failure = target.expect.fields["checkoutFailures"]
            self.assertEqual(start["name"], "getMore")
            code = row["fault"]["data"]["errorCode"]
            codes.append(code)
            reply = {"ok": 0.0, "code": code, "errmsg": "failed", "errorLabels": [model.LABEL]}
            event = {"requestId": Long(11), "reply": reply}
            env = {start["requestId"].name: Long(11)}
            check(failure, [event], env)
            for bad in [[], [event, event], [{**event, "requestId": Long(12)}],
                        [{**event, "reply": {**reply, "errorLabels": []}}],
                        [{**event, "reply": {**reply, "code": 43}}]]:
                with self.assertRaises(Violation):
                    check(failure, bad, dict(env))
        self.assertCountEqual(codes, model.CHECKOUT)

    def test_missing_cursor_cannot_match_the_checkout_fault(self):
        arm, miss, start, selected, off = server_watch.preflight()
        self.assertEqual(arm.request["mode"], {"times": 1})
        self.assertEqual(miss.expect.fields["code"].value, 43)
        self.assertEqual(selected.request["getMore"].name, start.expect.fields["cursor"].fields["id"].name)
        self.assertEqual(selected.expect.fields["code"].value, arm.request["data"]["errorCode"])
        self.assertEqual(off.expect.fields["count"].value, 1)

    def test_consecutive_losses_allow_empty_reopens_and_exactly_three_returns(self):
        for a in (True, False):
            for b in (True, False):
                pattern, actual, env = self.series(a, b)
                check(pattern, actual, env)
                self.assertEqual(env["position1"], {"t": 2})
                self.assertEqual(env["delivered0"], {"t": 3 if a and b else 2 if a else 1})

    def test_consecutive_trace_rejects_stale_positions_and_missing_or_extra_traffic(self):
        pattern, actual, env = self.series(True, True)
        for bad in range(5):
            changed = deepcopy(actual)
            last = changed[-1]
            if bad == 0:
                last["reopens"][1]["events"][-1]["command"]["pipeline"][0]["$changeStream"]["resumeAfter"] = {"t": 0}
            elif bad == 1:
                last["reopens"].pop()
            elif bad == 2:
                changed[0]["events"].append({"name": "aggregate"})
            elif bad == 3:
                changed[0]["priorCounts"][0] = 1
            else:
                last["watchApplied"].pop()
            with self.assertRaises(Violation):
                check(pattern, changed, env)

    def test_fault_boundary_excludes_other_commands_and_reply_loss(self):
        for cmd, action in (("insert", "close"), ("getMore", "lose")):
            with self.assertRaises(ValueError):
                loss.Attempts([], [cmd], [action], watch=True)
        row = deepcopy(self.rows[model.LABELS, 17])
        row["fault"]["data"]["failCommands"] = ["find"]
        with self.assertRaises(Unsupported):
            model.compile_program(row)
