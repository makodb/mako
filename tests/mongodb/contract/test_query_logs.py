"""The log observer must bind every visible output to a complete private record."""

from dataclasses import replace
from json import dumps
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest

import contract
import log_target
import run
from mongo80 import query_logs as logs, query_telemetry as stats
from mongo80.terms import Violation, check


def line(ident, level, **attrs):
    return dumps({"t": {"$date": "sample"}, "s": level, "c": "QRYSTATS", "ctx": "conn1",
                  "id": ident, "msg": "sample", "attr": attrs}, separators=(",", ":"))


def records(step):
    rows = [line(1, "I")]
    if step.level:
        rows.append(line(logs.INVOKE, "D1", commandSpec=logs.REDACTED if step.transform else {}))
    if step.level == 3 and step.transform:
        for field, _, marker in reversed(logs.SHAPES):
            shape = " ".join(("key:", "queryShape", stats.token(logs.DB), stats.token(logs.COLL),
                              stats.token(field), marker, "Z" * 1100))
            rows.append(line(logs.OUTPUT, "D3", thisOutput=shape))
        rows.append(line(logs.FINISH, "D3"))
    return rows


def data(rows):
    return ("\n".join(rows) + "\n").encode()


class QueryLogs(unittest.TestCase):
    def test_six_isolated_windows(self):
        plans = logs.histories()
        self.assertEqual(len(plans), 6)
        self.assertEqual(list(run.deployments(plans)), [(stats.PROFILE, [p]) for p in plans])
        for plan in plans:
            step = plan.steps[-1]
            self.assertTrue(step.level in (0, 1, 3))
            self.assertEqual(len([s for s in plan.steps if s.command == "find"]), 2)
            rows = records(step)
            log = [r[:1024] for r in rows]
            check(step.expect, {"ok": 1.0, "totalLinesWritten": len(log), "log": log}, {})
            logs.verify(step, log, data(rows))
            with self.assertRaises(Violation):
                logs.verify(step, [*log, line(logs.FINISH, "D3")], data(rows))
            with self.assertRaisesRegex(ValueError, "sampled statistics"):
                contract.validate([replace(plan, profile="standalone")], contract.rulebook())

    def test_mask_and_shape(self):
        step = logs.program(3, True).steps[-1]
        good = records(step)
        for altered in (good[:-1], [*good[:3], good[2], good[-1]], [*good[:2], good[-1], *good[2:4]],
                        [good[0], good[1].replace("###", "key"), *good[2:]],
                        [*good[:2], good[2].replace("?string", "?number"), *good[3:]]):
            with self.assertRaises(Violation):
                logs.verify(step, altered, data(altered))
        for secret in (logs.DB, logs.COLL, *[str(x) for row in logs.SHAPES for x in row[:2]]):
            altered = [*good[:2], good[2].replace("ZZZ", "ZZZ" + secret, 1), *good[3:]]
            with self.assertRaises(Violation) as error:
                logs.verify(step, altered, data(altered))
            self.assertNotIn(secret, str(error.exception))

    def test_truncated_buffer_cannot_hide_an_unmasked_suffix(self):
        step = logs.program(3, True).steps[-1]
        full = records(step)
        public = [line[:1024] for line in full]
        logs.verify(step, public, data(full))
        full[2] = full[2].replace("ZZZZZZZ", logs.DB, 1)
        with self.assertRaises(Violation):
            logs.verify(step, public, data(full))
        full[2] = records(step)[2][:-3] + logs.COLL + '"}}'
        with self.assertRaisesRegex(Violation, "unmasked"):
            logs.verify(step, public, data(full))
        with self.assertRaises(Violation):
            logs.verify(step, public, data(public))
        with self.assertRaises(Violation):
            logs.verify(step, public, data([*records(step), records(step)[2]]))

    def test_duplicate_json_and_different_buffer(self):
        step = logs.program(1, True).steps[-1]
        full = records(step)
        duplicate = full[1].replace('"id":', '"id":1,"id":')
        for altered in ([], [full[0]], [full[0], duplicate], [*full, full[1]], [full[0]] * 1024):
            with self.assertRaises(Violation):
                logs.verify(step, altered, data(full))
        wrong = [full[0], full[1].replace("conn1", "conn2")]
        with self.assertRaises(Violation):
            logs.verify(step, wrong, data(full))

    def test_private_file_boundary(self):
        step = logs.program(1, False).steps[-1]
        full = records(step)
        with TemporaryDirectory() as path:
            deployment = SimpleNamespace(data=Path(path), profile=stats.PROFILE)
            reply = {"log": full}
            with self.assertRaises(Violation):
                log_target.query_events(deployment, step, reply)
            active = deployment.data / "mongod.log"
            active.write_bytes(data(full))
            log_target.query_events(deployment, step, reply)
            (deployment.data / "mongod.log.old").symlink_to(active)
            with self.assertRaises(Violation):
                log_target.query_events(deployment, step, reply)
            deployment.profile = "standalone"
            with self.assertRaises(ValueError):
                log_target.query_events(deployment, step, reply)
