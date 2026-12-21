from dataclasses import replace
import socket
import unittest

import contract
import driver
import loss
import sources
import wire
from mongo80 import grid_retries as model
from mongo80.terms import Binary, Long, Violation, check


class GridRetries(unittest.TestCase):
    def test_published_cases_have_exact_programs_and_scope(self):
        rows = [r for r in sources.rows("unified") if r["suite"].startswith(model.SUITE)]
        expected = {(c.suite + ".json", c.index): c.compile()[0].name for c in model.cases()}
        self.assertEqual(len(expected), 34)
        self.assertEqual({(r["suite"], r["testIndex"]): r["history"] for r in rows}, expected)
        for row in rows:
            self.assertEqual(any(key.startswith("composed") for key in row["checked"]), "ByName" in row["suite"])

    def test_rev_order_uses_dates_and_both_skip_directions(self):
        for plan, (direction, skip, value) in zip(model.histories()[-4:],
                                                 [(-1, 0, 51), (-1, 1, 34), (1, 0, 17), (1, 1, 34)], strict=True):
            query, = (c for c in plan.steps if "client.grid_revision" in c.rules)
            body = query.expect.fields["events"][0]["command"].fields
            self.assertEqual(body["sort"], {"uploadDate": direction})
            self.assertEqual((body.get("skip", 0), body["limit"]), (skip, 1))
            first, eof = (s for s in plan.steps if s.request["api"] == "mongoc_gridfs_file_readv")
            self.assertEqual(first.expect.fields["data"], Binary(bytes([value])))
            self.assertEqual(eof.expect.fields["count"], Long(0))
            self.assertEqual(eof.expect.fields["events"], [])

    def test_only_metadata_retries_and_failure_never_reads_chunks(self):
        for case in model.cases():
            plan, offset = case.compile()
            steps = plan.steps[offset:]
            calls = [event for s in steps for event in s.expect.fields["events"]]
            success = case.count == 0 or case.count == 1 and case.enabled
            self.assertIs(steps[0].expect.fields["success"], success)
            namespaces = [e["command"].fields["find"].split(".")[-1] for e in calls]
            attempts = 2 if case.count and case.enabled else 1
            self.assertEqual(namespaces, ["files"] * attempts + ["chunks"] * int(success))
            if attempts == 2:
                self.assertEqual(calls[0], calls[1])
            if case.count:
                with self.assertRaises(Violation):
                    check(steps[0].expect.fields["findFaultsApplied"], [], {})

    def test_malformed_and_incomplete_schedules_cannot_open_a_connection(self):
        plan = model.histories()[1]
        lookup, = (s for s in plan.steps if "findFaults" in s.request)
        bad = replace(lookup, request={**lookup.request, "findFaults": [1]})
        changed = replace(plan, steps=tuple(bad if s is lookup else s for s in plan.steps))
        for invalid in (changed, replace(plan, steps=plan.steps[:-1]), replace(plan, retry_reads=False)):
            with self.assertRaisesRegex(ValueError, "invalid GridFS lookup program"):
                contract.validate([invalid], contract.rulebook(), "client")
            with self.assertRaisesRegex(ValueError, "invalid GridFS fault schedule"):
                driver.observe(None, 1, invalid)
        for bad in ([True], [3, 1, 4], ["hello"], [0]):
            with self.assertRaises(ValueError), loss.discard_first(1, "find", before=True, find_faults=bad):
                self.fail("invalid relay opened")

    def test_injected_errors_echo_request_ids_and_preserve_the_next_read(self):
        with socket.socket() as listener:
            listener.settimeout(3)
            listener.bind(("127.0.0.1", 0))
            listener.listen()
            with loss.discard_first(listener.getsockname()[1], "find", before=True,
                                    find_faults=[10107, 10107]) as relay:
                with wire.connect(relay.server_address[1]) as client, listener.accept()[0] as upstream:
                    upstream.settimeout(3)
                    for request_id in (7, 19):
                        client.sendall(wire.frame(request_id, {"find": "f", "$db": "contract"}))
                        reply = wire.reply(loss.frame(client), request_id)
                        self.assertEqual((reply["ok"], reply["code"]), (0, 10107))
                    next_read = wire.frame(43, {"find": "g", "$db": "contract"})
                    client.sendall(next_read)
                    self.assertEqual(loss.frame(upstream), next_read)
                    reply = wire.frame(94, {"ok": 1})
                    upstream.sendall(reply)
                    self.assertEqual(loss.frame(client), reply)
            self.assertEqual(relay.applied, [10107, 10107])
