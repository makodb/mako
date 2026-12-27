import unittest

from mongo80 import request_metadata as metadata
from mongo80.terms import Binary, Long, Millis, Timestamp, Violation, check, resolve


class RequestMetadata(unittest.TestCase):
    def test_forward_signature_and_directional_time_constraints(self):
        initial, successor = metadata.clocks("replica").steps
        env = {}
        clock = {"clusterTime": Timestamp(40), "signature": {"keyId": Long(9), "hash": Binary(bytes(range(20)))}}
        check(initial.expect, {"ok": 1, "n": 3, "operationTime": Timestamp(33), "$clusterTime": clock}, env)
        request = resolve(successor.request, env)
        self.assertEqual(request["$clusterTime"], clock)
        self.assertEqual(request["readConcern"]["afterClusterTime"], Timestamp(33))
        response = {"ok": 1, "cursor": {"ns": request["$db"] + ".rows", "id": Long(0), "firstBatch": metadata.ROWS},
                    "$clusterTime": clock, "operationTime": Timestamp(38)}
        check(successor.expect, response, env)
        for bad in ({"operationTime": Timestamp(32)}, {"$clusterTime": {**clock, "clusterTime": Timestamp(39)}}):
            with self.assertRaises(Violation):
                check(successor.expect, {**response, **bad}, env)

    def test_no_sync_source_allows_an_implicit_port_only(self):
        fields = metadata.replication("oplog").steps[-1].expect.fields["$oplogQueryData"]
        env = {"term": Long(4), "committed": Timestamp(9)}
        time = {"ts": Timestamp(10), "t": Long(4)}
        reply = {"lastOpCommitted": time, "lastOpWritten": time, "lastOpApplied": time,
                 "rbid": 1, "primaryIndex": 0, "syncSourceIndex": -1, "lastCommittedWall": Millis(10)}
        for host in ("", ":27017"):
            check(fields, {**reply, "syncSourceHost": host}, env)
        for host in (":27018", "localhost:27017", "host", None):
            with self.assertRaises(Violation):
                check(fields, {**reply, "syncSourceHost": host}, env)
        with self.assertRaises(Violation):
            check(fields, {**reply, "syncSourceHost": "", "syncSourceIndex": 0}, env)

    def test_term_matches_the_majority_write_and_every_cursor_request(self):
        _, _, status, find, more, empty, _ = metadata.await_data().steps
        env = {}
        stamp = {"ts": Timestamp(15), "t": Long(4)}
        body = {"ok": 1, "myState": 1, "syncSourceHost": "", "syncSourceId": -1,
                "term": Long(4), "optimes": {"lastCommittedOpTime": stamp}}
        for bad in (Long(5), 4):
            with self.assertRaises(Violation):
                check(status.expect, {**body, "term": bad}, env)
        self.assertFalse(env)
        check(status.expect, body, env)
        env["live"] = Long(21)
        for step in (find, more, empty):
            self.assertEqual(resolve(step.request, env)["term"], Long(4))
        for step in (more, empty):
            self.assertEqual(resolve(step.request, env)["lastKnownCommittedOpTime"], stamp)
        with self.assertRaises(Violation):
            check(empty.expect.fields["cursor"].fields["nextBatch"], metadata.ROWS[2:], env)
