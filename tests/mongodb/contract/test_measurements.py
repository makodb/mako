from dataclasses import replace
import unittest

import contract
from mongo80 import measurements as ts
from mongo80.terms import Long, Millis, Violation, check, resolve
import sources


def cursor(name, batch):
    return {"ok": 1, "cursor": {"ns": "sensors." + name, "id": Long(0), "firstBatch": batch}}


class SeriesTests(unittest.TestCase):
    def test_c_driver_must_follow_its_own_handle_and_namespace(self):
        plan = ts.client_batches()
        _, insert, find = plan.steps
        name = find.request["collection"]
        third, a, b = insert.request["documents"]
        for suffix in (name, "system.buckets." + name):
            ns = "contract." + suffix
            find_event = {"find": name, "filter": {}, "sort": {"time": 1}, "batchSize": 2}
            more = {"getMore": Long(19), "collection": suffix, "batchSize": Long(2)}
            def observed(continuation, count=1):
                return {"success": True, "rows": [a, b, third],
                        "batches": [{"id": Long(19), "ns": ns, "count": 2},
                                    {"id": Long(0), "ns": ns, "count": count}],
                        "events": [{"command": cmd, "name": next(iter(cmd)), "database": "contract"}
                                   for cmd in (find_event, continuation)]}
            check(find.expect, observed(more), {})
            for bad in (observed({**more, "getMore": Long(13)}), observed({**more, "collection": "wrong"}),
                        observed({**more, "collection": ns}), observed(more, 2)):
                with self.assertRaises(Violation):
                    check(find.expect, bad, {})
        for req in ({k: v for k, v in find.request.items() if k != "observeCursor"},
                    {**find.request, "observeTimes": True}):
            changed = replace(plan, steps=(*plan.steps[:-1], replace(find, request=req)))
            with self.assertRaisesRegex(ValueError, "incomplete (measurement cursor|logical clock) observations"):
                contract.validate([changed], contract.rulebook(), "client")

    def test_cursor_uses_only_the_public_or_paired_bucket_namespace(self):
        plan = next(ts.histories())
        _, insert, first, more = plan.steps
        name = first.request["find"]
        third, a, b = insert.request["documents"]
        def opened(ns, handle=Long(7), rows=None):
            return {"ok": 1, "cursor": {"id": handle, "ns": ns, "firstBatch": rows if rows is not None else [a, b]}}
        for coll in (name, "system.buckets." + name):
            ns = "sensors." + coll
            env = {}
            check(first.expect, opened(ns), env)
            continuation = resolve(more.request, env)
            self.assertEqual(continuation, {"getMore": Long(7), "collection": coll, "batchSize": 2, "$db": "sensors"})
            final = {"id": Long(0), "ns": ns, "nextBatch": [third]}
            check(more.expect, {"ok": 1, "cursor": final}, env)
            other = "sensors." + ("system.buckets." + name if coll == name else name)
            for bad in ({"ns": other}, {"id": Long(7)}, {"nextBatch": []}, {"nextBatch": [b]}):
                with self.assertRaises(Violation):
                    check(more.expect, {"ok": 1, "cursor": {**final, **bad}}, env)
            for bad in (opened(ns, Long(0)), opened(ns, 7), opened(ns, rows=[a]),
                        opened("other." + coll), opened(ns + ".other"), opened(ns + "\x00")):
                with self.assertRaises(Violation):
                    check(first.expect, bad, {})
        with self.assertRaises(Violation):
            resolve(more.request, {"measurement_ns": "sensors." + name, "measurement_cursor": Long(0)})

    def test_every_driver_input_and_expected_date_survives(self):
        cases = sources.rows("time_series")
        self.assertEqual([c["line"] for c in cases], [42, 104, 255])
        all_fields, duplicate, custom = ts.clients(cases)
        self.assertEqual([s.command for s in all_fields.steps], ["create", "drop", "create", "listCollections"])
        self.assertEqual(custom.steps[2].request["opts"]["timeseries"], {**ts.DEFAULT, **ts.CUSTOM})
        insert, read = duplicate.steps[-2:]
        docs = insert.request["documents"]
        self.assertEqual([d["_id"] for d in docs], [1, 1])
        self.assertEqual([d["time"] for d in docs], [Millis(1552949630482), Millis(1552949630483)])
        check(read.expect.fields["rows"], docs, {})
        for invalid in (docs[:1], docs[::-1], [docs[0], docs[0]]):
            with self.assertRaises(Violation):
                check(read.expect.fields["rows"], invalid, {})
        changed = [cases[0], {**cases[1], "result": cases[1]["result"][:1]}, cases[2]]
        with self.assertRaises(ValueError):
            list(ts.clients(changed))

    def test_only_duplicate_vector_needs_historical_setting(self):
        clients = [p for p in contract.compile_plans("time-series") if "api" in p.steps[0].request]
        self.assertEqual([p.profile for p in clients], ["standalone", ts.DRIVER, "standalone",
                                                       "standalone", "standalone"])
        with self.assertRaisesRegex(ValueError, "historical measurement"):
            contract.validate([replace(clients[1], profile="standalone")], contract.rulebook(), "client")

    def test_bucket_boundaries_require_a_pair_and_no_granularity(self):
        for n, accepted in ((0, False), (1, True), (31536000, True), (31536001, False), (True, False)):
            self.assertEqual(ts.valid({"timeseries": {**ts.DEFAULT, **dict.fromkeys(ts.CUSTOM, n)}}), accepted)
        for changed in ({}, {**ts.META, "metaField": "_id"}, {**ts.META, "metaField": "time"},
                        {**ts.DEFAULT, "bucketRoundingSeconds": 1}, {**ts.DEFAULT, "bucketMaxSpanSeconds": 1},
                        {**ts.META, **ts.CUSTOM, "granularity": "minutes"},
                        {**ts.META, **ts.CUSTOM, "bucketRoundingSeconds": 1}):
            self.assertFalse(ts.valid({"timeseries": changed}))

    def test_public_catalog_rejects_regular_collection_or_lost_setting(self):
        s = ts.Series("catalog")
        s.create(ts.META, expireAfterSeconds=42)
        s.catalog()
        opts = {"timeseries": ts.META, "expireAfterSeconds": Long(42)}
        row = {"name": s.name, "type": "timeseries", "options": opts}
        check(s.steps[-1].expect, cursor("$cmd.listCollections", [row]), {})
        for bad in ({**row, "type": "collection"}, {**row, "options": {"timeseries": ts.META}},
                    {**row, "options": {**opts, "timeseries": ts.DEFAULT}}):
            with self.assertRaises(Violation):
                check(s.steps[-1].expect, cursor("$cmd.listCollections", [bad]), {})

    def test_index_order_and_no_automatic_identifier_index(self):
        s = ts.Series("index")
        s.create(ts.META)
        s.indexes()
        index = {"name": "compound", "key": {"meta": 1, "time": 1}}
        check(s.steps[-1].expect, cursor(s.name, [index]), {})
        for rows in ([], [{**index, "unique": True}], [{**index, "key": {"time": 1, "meta": 1}}],
                     [index, {"key": {"_id": 1}, "name": "_id_"}]):
            with self.assertRaises(Violation):
                check(s.steps[-1].expect, cursor(s.name, rows), {})

    def test_bad_measurements_report_input_positions_and_preserve_multiplicity(self):
        first, last = ts.duplicate_rows()
        for ordered in (True, False):
            s = ts.Series("dates")
            s.create(ts.META)
            s.insert([first, {"_id": 1}, {"_id": 1, "time": 42}, last], ordered=ordered)
            s.find()
            expected = [first] if ordered else [last, first]
            check(s.steps[-1].expect, cursor(s.name, expected), {})
            errors = [{"index": i, "code": 1, "errmsg": "invalid"} for i in ([1] if ordered else [1, 2])]
            result = {"ok": 1, "n": len(expected), "writeErrors": errors}
            check(s.steps[-2].expect, result, {})
            with self.assertRaises(Violation):
                check(s.steps[-2].expect, {**result, "n": 0}, {})
            with self.assertRaises(Violation):
                check(s.steps[-2].expect, {**result, "writeErrors": errors[:-1]}, {})

    def test_reopen_requires_journaled_input(self):
        plan = ts.recovery()
        self.assertTrue(plan.steps[2].reopen_before)
        contract.recovery_boundary(plan, 2)
        create, insert, *reads = plan.steps
        bad = replace(insert, request={**insert.request, "writeConcern": {"w": 1}})
        with self.assertRaises(ValueError):
            contract.recovery_boundary(replace(plan, steps=(create, bad, *reads)), 2)
