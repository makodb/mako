import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import contract
import map_observer
import obligations
import sources
from mongo80 import driver_helpers as model
from mongo80.terms import Violation, check


class PublicReduction(unittest.TestCase):
    def test_only_the_published_helper_error_uses_the_new_observer(self):
        program = model.reduction()
        self.assertIn(program, contract.compile_plans(model.SUITE))
        rows = [(r, a) for r, a in zip(sources.rows("unified"), sources.rows("assertions"), strict=True)
                if r["suite"] == program.suite + ".json" and r["testIndex"] == program.index]
        (row, entry), = rows
        site, = [s for s in entry["sites"] if "helperHistory" in s]
        self.assertEqual((site["kind"], site["subject"], site["helperHistory"]), ("error", "mapReduce", program.name))
        fallback = {k: v for k, v in row.items() if k != "publicHelper"}
        self.assertEqual(obligations.disposition(fallback, site), ("partial", "mapWriteCommand"))
        self.assertNotIn(program.name, (row["history"], row["serverFault"]["history"]))

    def test_exception_and_persistent_effect_required_together(self):
        step, = model.reduction().steps
        outcome = {"install": {"ok": 1, "count": 1}, "off": {"ok": 1, "count": 2},
                   "result": {"writeConcern": 79}, "input": [{"_id": 1, "x": 11}, {"_id": 2, "x": 22}],
                   "output": [{"_id": 0, "value": 35.0}]}
        check(step.expect, outcome, {})
        for invalid in ({"off": {"ok": 1, "count": 1}}, {"result": {"code": 79}}, {"result": "success"},
                        {"input": []}, {"output": []}, {"output": [{"_id": 0, "value": 33}]}):
            with self.assertRaises(Violation):
                check(step.expect, {**outcome, **invalid}, {})

    def test_isolated_driver_receives_no_steps_or_controls(self):
        req = model.reduction().steps[0].request
        with patch.object(subprocess, "run") as process:
            process.return_value.stdout = '{"writeConcern":79}'
            self.assertEqual(map_observer.invoke(Path("driver"), 2301, req), {"writeConcern": 79})
            self.assertEqual(process.call_args.args[0][1:4], ["-I", "-B", "-S"])
            self.assertEqual(json.loads(process.call_args.kwargs["input"]), {
                "port": 2301, "database": req["database"], "collection": "coll", "arguments": req["arguments"]})
        with tempfile.TemporaryDirectory() as tmp:
            wheel = Path(tmp) / "wrong.whl"
            wheel.write_bytes(b"untrusted")
            with self.assertRaisesRegex(ValueError, "unverified"):
                map_observer.observe(wheel, {})
