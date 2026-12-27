from dataclasses import replace
import unittest
from unittest.mock import patch

import contract
import sources
from mongo80.stream_catalog import CatalogStream
from mongo80.stream_transaction import TransactionStream
from mongo80.streams import Change, Images, Stream, event
from mongo80.terms import (Binary, Bind, CollectionOf, Contains, IfPresent, Kind, Long, Millis, NamespaceIn,
                           OneOf, Ref, Timestamp, Unsupported, Violation, check, resolve)
import run
import wire


class StreamTests(unittest.TestCase):
    def test_expanded_events_use_the_collection_lifetime_and_previous_options(self):
        def notices(mode):
            plan = run.selected("streams", "stream_expanded_" + str(mode))[-1]
            return [s.expect.fields["cursor"].fields["nextBatch"][0] for s in plan.steps if s.pending]

        for mode in (False, None):
            ordinary = notices(mode)
            self.assertEqual([n.fields["operationType"] for n in ordinary], ["drop", "drop"])
            self.assertTrue(all("collectionUUID" in n.absent for n in ordinary))
        rows = [n.fields for n in notices(True)]
        self.assertEqual([n["operationType"] for n in rows], [
            "create", "createIndexes", "modify", "modify", "dropIndexes", "drop", "create", "drop"])
        first = rows[0]["collectionUUID"]
        last = rows[-1]["collectionUUID"]
        self.assertNotEqual(first, last)
        self.assertEqual([n["collectionUUID"] for n in rows], [first] * 6 + [last] * 2)
        with self.assertRaises(Violation):
            check(last, Binary(b"a" * 16, 4), {last.name: Binary(b"b" * 16, 4)})
        for row, old in zip(rows[2:4], (False, True)):
            state = row["stateBeforeChange"].fields["indexOptions"]
            check(state, {"hidden": old}, {})
            with self.assertRaises(Violation):
                check(state, {"hidden": not old}, {})

    def test_driver_image_examples_each_select_their_own_mode_and_outcome(self):
        plans = {p.name: p for p in run.selected("streams", None) if p.name.startswith("driver-stream_image_")}
        indexed = {row["history"] for row in sources.rows("examples") if
                   row["suite"].endswith("/change-streams-pre_and_post_images")}
        self.assertEqual(len(plans), 10)
        self.assertEqual(set(plans), indexed)
        for name, plan in plans.items():
            option, mode, capture = name.removeprefix("driver-stream_image_").split("_")
            open_call = next(s for s in plan.steps if s.command == "aggregate")
            [started] = open_call.expect.fields["events"]
            self.assertEqual(started["command"].fields["pipeline"], [{"$changeStream": {option: mode}}])
            step = next(s for s in plan.steps if s.command == "getMore")
            if mode == "required" and capture == "False":
                self.assertFalse(step.expect.fields["success"])
                [error] = [s for s in plan.steps if "client.image_status" in s.rules]
                with self.assertRaises(Violation):
                    check(error.expect, {"events": [], "success": True, "hasError": False}, {})
                [start, end] = [s.expect.fields["token"] for s in plan.steps if "token" in s.expect.fields]
                self.assertEqual(start, end)
            else:
                row = step.expect.fields["event"]
                self.assertEqual(row.fields["operationType"], "update")
                if mode == "off":
                    self.assertIn(option, row.absent)
                elif capture == "False":
                    self.assertIsNone(row.fields[option])
                else:
                    value = {"_id": 1, "x": 1} if option == "fullDocument" else {"_id": 1}
                    self.assertEqual(row.fields[option], value)

    def test_only_committed_notifications_appear_with_their_writer(self):
        m = TransactionStream("visibility")
        m.open()
        m.insert_pair(1, commit=False)
        self.assertFalse(m.log)
        self.assertEqual(set(m.model.state.data), {0})
        m.insert_pair(1, commit=True)
        self.assertEqual([c.key for c in m.log], [1, 2])
        self.assertEqual([c.transaction for c in m.log], [(m.owner, Long(2))] * 2)
        token, _ = m.next()
        row = m.model.steps[-1].expect.fields["cursor"].fields["nextBatch"][0].fields
        with self.assertRaises(Violation):
            check(row["txnNumber"], Long(1), {})
        with self.assertRaises(Violation):
            check(row["lsid"], {"id": "foreign"}, {m.owner.name: "writer"})
        m.close()
        m.open(resumeAfter=token)
        self.assertEqual(m.index, 1)
        self.assertNotEqual(m.next()[0], token)
        m.close()
        m.finish()

    def test_driver_uses_the_returned_namespace_for_each_watch_scope(self):
        for scope, db in (("database", "contract"), ("client", "admin")):
            plan = run.selected("streams", "driver-stream_" + scope)[-1]
            open_call = next(s for s in plan.steps if s.command == "aggregate")
            self.assertEqual(open_call.request["api"], "mongoc_" + scope + "_watch")
            [metadata] = open_call.expect.fields["batches"]
            [started] = open_call.expect.fields["events"]
            self.assertEqual(started["database"], db)
            stage = started["command"].fields["pipeline"][0]["$changeStream"]
            self.assertEqual(stage, {"allChangesForCluster": True} if scope == "client" else {})
            ns = metadata["ns"]
            self.assertEqual(ns.kind, NamespaceIn(db))
            for call in plan.steps:
                if call.command in ("getMore", "killCursors"):
                    [entry] = call.expect.fields["events"]
                    self.assertEqual(entry["database"], db)
                    key = "collection" if call.command == "getMore" else "killCursors"
                    self.assertEqual(entry["command"].fields[key], CollectionOf(Ref(ns.name), db))

    def test_invalidation_requires_closure_and_a_new_start_after_watch(self):
        stream = CatalogStream("drop")
        stream.open()
        token = stream.invalidate()
        self.assertIsNone(stream.handle)
        terminal = stream.model.steps[-1].expect.fields["cursor"].fields
        with self.assertRaises(Violation):
            check(terminal["id"], Long(55), {})
        with self.assertRaises(Unsupported):
            stream.open(resumeAfter=token)
        with self.assertRaises(Unsupported):
            stream.empty()
        stream.restart(token)
        _, reopen = [s for s in stream.model.steps if s.command == "aggregate" and
                     s.request["pipeline"][0]["$changeStream"]]
        self.assertEqual(reopen.request["pipeline"], [{"$changeStream": {"startAfter": token}}])

    def test_catalog_event_order_and_namespaces(self):
        for name, operations in (("dropDatabase", ["drop", "dropDatabase", "invalidate"]),
                                 ("rename", ["rename", "invalidate"])):
            plan = run.selected("streams", "stream_" + name)[-1]
            rows = [s.expect.fields["cursor"].fields["nextBatch"][0].fields for s in plan.steps if s.pending]
            self.assertEqual([row["operationType"] for row in rows], operations)
            if name == "rename":
                with self.assertRaises(Violation):
                    check(rows[0]["to"], rows[0]["ns"].fields, {})
            else:
                with self.assertRaises(Violation):
                    check(rows[1]["ns"], rows[0]["ns"].fields, {})

    def test_collection_name_is_derived_only_from_the_bound_database_namespace(self):
        suffix = CollectionOf(Ref("ns"), "admin")
        for bad in ("lost", "admin.", "foreign.a", "admin.a\0b", None):
            with self.assertRaises(Violation):
                check(NamespaceIn("admin"), bad, {})
            with self.assertRaises(Violation):
                resolve(suffix, {"ns": bad})
        env = {}
        check(Bind("ns", NamespaceIn("admin")), "admin.stream.part", env)
        self.assertEqual(resolve(suffix, env), "stream.part")
        check(suffix, "stream.part", env)
        with self.assertRaises(Violation):
            check(suffix, "part", env)

    def test_stream_scope_and_namespace_ownership(self):
        for scope in ("collection", "database", "cluster"):
            plan = run.selected("streams", "stream_scope_" + scope)[-1]
            rows = [s.expect.fields["cursor"].fields["nextBatch"][0] for s in plan.steps if s.pending]
            self.assertEqual([row.fields["documentKey"]["_id"] for row in rows],
                             {"collection": [3], "database": [1, 3], "cluster": [1, 2, 3]}[scope])
            if scope != "collection":
                get = next(s for s in plan.steps if s.command == "getMore")
                kill = next(s for s in plan.steps if s.command == "killCursors")
                self.assertEqual(get.request["collection"], kill.request["killCursors"])
                self.assertIsInstance(get.request["collection"], CollectionOf)

    def test_one_optional_cleanup_cannot_introduce_a_handle_or_swallow_retries(self):
        events = ["getMore", IfPresent("killCursors"), "aggregate", "getMore"]
        check(events, ["getMore", "aggregate", "getMore"], {})
        check(events, ["getMore", "killCursors", "aggregate", "getMore"], {})
        for bad in (["getMore", "getMore"], ["getMore", "getMore", "aggregate", "getMore"]):
            with self.assertRaises(Violation):
                check(events, bad, {})
        with self.assertRaises(Violation):
            check([IfPresent(1), IfPresent(2)], [1], {})
        with self.assertRaisesRegex(ValueError, "cannot introduce handles"):
            list(contract.handles(IfPresent(Bind("maybe", Kind.TOKEN))))

    def test_lost_reply_cannot_advance_the_resume_position(self):
        plan = run.selected("streams", "driver-stream_resume")[-1]
        watch = next(s for s in plan.steps if s.command == "aggregate")
        cached = watch.expect.fields["batches"][0]["postBatchResumeToken"]
        call = next(s for s in plan.steps if "dropReply" in s.request)
        fields = call.expect.fields
        _, cleanup, resume, more = fields["events"]
        self.assertEqual(cleanup.pattern["command"].fields["cursors"], [Ref("stream")])
        stage = resume["command"].fields["pipeline"][0]["$changeStream"]
        self.assertEqual(stage, {"resumeAfter": Ref(cached.name)})
        self.assertEqual(more["command"].fields["getMore"], Bind("resumed", Kind.LIVE_CURSOR))
        with self.assertRaises(Violation):
            check(fields["event"].fields["_id"], {"x": 2}, {"lostToken": {"x": 1}})
        with self.assertRaisesRegex(ValueError, "reply-loss schedule"):
            contract.validate([replace(plan, retry_reads=True)], contract.rulebook(), "client")

    def test_client_retains_the_latest_post_batch_token(self):
        plan = run.selected("streams", "driver-stream_lifecycle")[-1]
        tokens = []
        for i, call in enumerate(plan.steps):
            if "observeStream" not in call.request:
                continue
            [metadata] = call.expect.fields["batches"]
            handle = metadata["postBatchResumeToken"]
            tokens.append(handle.name)
            status, getter = plan.steps[i + 1:i + 3]
            self.assertFalse(status.expect.fields["hasError"])
            self.assertEqual(getter.expect.fields["token"], Ref(handle.name))
            with self.assertRaises(Violation):
                check(getter.expect, {"success": True, "events": [], "token": {"stale": 1}},
                      {handle.name: {"new": 1}})
            [event] = call.expect.fields["events"]
            cmd = event["command"]
            if call.command == "getMore":
                self.assertEqual(cmd.fields["lsid"], {"id": Ref("reader")})
                self.assertIs(type(cmd.fields["maxTimeMS"]), Long)
                self.assertEqual(call.expect.fields["success"], metadata["count"] == 1)
            else:
                self.assertIn("maxTimeMS", cmd.absent)
        self.assertEqual(len(set(tokens)), 6)

    def test_client_distinguishes_open_failure_from_empty_iteration(self):
        plan = run.selected("streams", "driver-stream_invalid")[-1]
        status = next(s for s in plan.steps if "hasError" in s.expect.fields)
        with self.assertRaises(Violation):
            check(status.expect, {"success": True, "events": [], "hasError": False}, {})
        self.assertFalse(any(s.command == "killCursors" for s in plan.steps))

    def setUp(self):
        self.ns = {"db": "contract", "coll": "items"}
        self.meta = {"_id": {"opaque": 1}, "ns": self.ns, "documentKey": {"_id": 1},
                     "clusterTime": Timestamp(2**32 + 1), "wallTime": Millis(123)}
        self.change = Change("update", 1, {"_id": 1, "v": 4, "tag": "old"}, {"_id": 1, "v": 5})
        self.delta = {"updatedFields": {"v": 5}, "removedFields": ["tag"], "truncatedArrays": []}

    def test_point_in_time_images_are_neither_later_values_nor_omitted_fields(self):
        row = {**self.meta, "operationType": "update", "updateDescription": self.delta}
        for captured in (False, True):
            change = replace(self.change, captured=captured)
            later = {"_id": 1, "v": 10}
            images = Images("whenAvailable", "whenAvailable")
            expected = event(change, self.ns, Kind.TOKEN, Kind.LOGICAL_TIME, False, later, images)
            before = change.before if captured else None
            after = change.after if captured else None
            valid = {**row, "fullDocument": after, "fullDocumentBeforeChange": before}
            check(expected, valid, {})
            for key in ("fullDocument", "fullDocumentBeforeChange"):
                for bad in ({k: v for k, v in valid.items() if k != key}, {**valid, key: later}):
                    with self.assertRaises(Violation):
                        check(expected, bad, {})
        with self.assertRaises(Unsupported):
            Images(after="required").stage(True)

    def test_pre_image_capture_uses_the_setting_at_each_write(self):
        plan = run.selected("streams", "stream_images_toggle")[-1]
        rows = [s.expect.fields["cursor"].fields["nextBatch"][0] for s in plan.steps if s.pending]
        first, second, removed = rows
        self.assertIsNone(first.choices[0].fields["fullDocumentBeforeChange"])
        self.assertEqual(second.choices[0].fields["fullDocumentBeforeChange"]["v"], 4)
        self.assertEqual(second.choices[0].fields["fullDocument"]["v"], 6)
        self.assertIsNone(removed.fields["fullDocumentBeforeChange"])

    def test_required_image_fails_and_cursor_is_accounted_for(self):
        plan = run.selected("streams", "stream_images_missing")[-1]
        error = next(s for s in plan.steps if "stream.missing_image" in s.rules)
        with self.assertRaises(Violation):
            check(error.expect, {"ok": 1}, {})
        cleanup = next(s for s in plan.steps if "stream.cleanup" in s.rules)
        env = {error.request["getMore"].name: Long(11)}
        for killed, lost in ((True, True), (False, False)):
            with self.assertRaises(Violation):
                check(cleanup.expect, {"ok": 1, "cursorsAlive": [], "cursorsUnknown": [],
                                       "cursorsKilled": [Long(11)] if killed else [],
                                       "cursorsNotFound": [Long(11)] if lost else []}, env)

    def test_exact_delta_or_complete_replacement(self):
        pattern = event(self.change, self.ns, Bind("id", Kind.TOKEN), Kind.LOGICAL_TIME)
        update = {**self.meta, "operationType": "update", "updateDescription": self.delta}
        full = {**self.meta, "operationType": "replace", "fullDocument": self.change.after}
        for valid in (update, full):
            env = {}
            check(pattern, valid, env)
            self.assertEqual(env, {"id": {"opaque": 1}})
        for bad in ({**full, "fullDocument": self.change.before},
                    {**update, "updateDescription": {**self.delta, "removedFields": []}},
                    {**update, "fullDocument": self.change.after}, {**update, "wallTime": Timestamp(1)},
                    {**update, "collectionUUID": 1}, {**full, "txnNumber": Long(1)},
                    {**update, "_id": {}}, {**update, "documentKey": {"_id": 2}}):
            env = {}
            with self.assertRaises(Violation):
                check(pattern, bad, env)
            self.assertFalse(env)

    def test_lookup_after_deletion_must_return_null(self):
        pattern = event(self.change, self.ns, Kind.TOKEN, Kind.LOGICAL_TIME, True, None)
        row = {**self.meta, "operationType": "update", "updateDescription": self.delta}
        check(pattern, {**row, "fullDocument": None}, {})
        for bad in (row, {**row, "fullDocument": self.change.after}):
            with self.assertRaises(Violation):
                check(pattern, bad, {})

    def test_alternatives_cannot_diverge_on_bindings_or_overlap(self):
        one = Contains({"id": Bind("x", Kind.TOKEN)})
        with self.assertRaisesRegex(ValueError, "same handle contract"):
            list(contract.handles(OneOf((one, Contains({})))))
        env = {}
        with self.assertRaises(Violation):
            check(OneOf((one, one)), {"id": {"v": 1}}, env)
        self.assertFalse(env)

    def test_resume_and_start_time_have_different_boundaries(self):
        m = Stream("boundary")
        with self.assertRaises(Unsupported):
            m.open(resumeAfter=Ref("unknown"))
        m.open()
        m.write("insert", 1, {"v": 4})
        token, time = m.next()
        m.close()
        with self.assertRaises(Unsupported):
            m.open(resumeAfter=token, startAfter=token)
        m.write("insert", 2, {"v": 8})
        m.open(startAtOperationTime=time)
        self.assertEqual(m.next(), (token, time))
        m.close()
        m.open(resumeAfter=token)
        second, _ = m.next()
        self.assertNotEqual(second, token)
        self.assertEqual(m.index, 2)
        row = m.model.steps[-1].expect.fields["cursor"].fields["nextBatch"][0]
        with self.assertRaises(Violation):
            check(row.fields["_id"], self.meta["_id"], {token.name: self.meta["_id"]})
        m.close()
        m.finish()

    def test_wait_repeats_only_empty_batches_on_this_stream(self):
        plan = run.selected("streams", "stream_resumeAfter")[-1]
        step = next(s for s in plan.steps if s.pending)
        c = step.request["collection"]
        env = {step.request["getMore"].name: Long(72)}
        cursor = {"ns": "contract." + c, "nextBatch": [], "id": Long(72), "postBatchResumeToken": {"p": 1}}
        row = {**self.meta, "operationType": "insert", "ns": {"db": "contract", "coll": c},
               "fullDocument": {"_id": 1, "v": 8}}
        pending = {"ok": 1, "cursor": cursor}
        ready = {"ok": 1, "cursor": {**cursor, "nextBatch": [row]}}
        for bad in ({"ok": 0}, {"ok": 1, "cursor": {**cursor, "id": Long(0)}},
                    {"ok": 1, "cursor": {**cursor, "nextBatch": [self.meta]}}):
            with patch.object(wire, "observe", side_effect=[bad, ready]) as seen, self.assertRaises(Violation):
                wire.exchange(None, 1, step, env)
            seen.assert_called_once()
        with patch.object(wire, "observe", side_effect=[pending, ready]) as seen, patch.object(wire.time, "sleep"):
            wire.exchange(None, 1, step, env)
            self.assertEqual(seen.call_count, 2)
        with patch.object(wire, "observe", return_value=pending), patch.object(
                wire.time, "monotonic", side_effect=[0, 31]), self.assertRaises(TimeoutError):
            wire.exchange(None, 1, step, {step.request["getMore"].name: Long(72)})
        bad = replace(plan, steps=tuple(replace(s, pending=Contains({})) if s.pending else s for s in plan.steps))
        with self.assertRaisesRegex(ValueError, "invalid stream wait"):
            contract.validate([bad], contract.rulebook())
