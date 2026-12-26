"""A candidate matrix must identify the manifest it will be installed with."""

import gc
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import contract
import contract_export
import sources


class ExportBundle(unittest.TestCase):
    def test_parallel_invocation_inherits_compiled_plans(self):
        parent = os.getpid()
        started = []

        def digest(plans):
            self.assertEqual(started, ["all"])
            self.assertNotEqual(os.getpid(), parent)
            self.assertFalse(gc.isenabled())
            return {"example": "1" * 64}

        def matrix(*, details):
            self.assertTrue(details)
            self.assertFalse(gc.isenabled())
            self.assertEqual(os.getpid(), parent)
            return {"matrix": True}

        enabled = gc.isenabled()
        with (patch.object(contract, "compile_plans", side_effect=started.append),
              patch.object(contract_export, "hashes", side_effect=digest),
              patch.object(contract, "coverage", side_effect=matrix)):
            manifest, report = contract_export._proposal(True)
        self.assertEqual(gc.isenabled(), enabled)
        self.assertEqual(manifest, ("1" * 64 + "  example\n").encode("ascii"))
        self.assertEqual(report, {"matrix": True})

    def test_failed_child_leaves_no_bundle(self):
        enabled = gc.isenabled()
        with (TemporaryDirectory() as tmp,
              patch.object(contract, "compile_plans"),
              patch.object(contract_export, "hashes", side_effect=ValueError("invalid history")),
              patch.object(contract, "coverage", return_value={})):
            output = Path(tmp) / "out"
            with self.assertRaisesRegex(ValueError, "invalid history"):
                contract_export.bundle(output, parallel=True)
            self.assertFalse(output.exists())
        self.assertEqual(gc.isenabled(), enabled)

    def export(self, root, *, change=False):
        rows = {"example": "1" * 64}

        def coverage(*, details):
            self.assertTrue(details)
            if change:
                (root / "rules.json").write_text("[]")
            return {"specSHA256": contract.contract_id()}

        with (patch.object(contract_export, "hashes", return_value=rows),
              patch.object(contract, "coverage", side_effect=coverage),
              patch.object(contract.matrix, "markdown", side_effect=lambda r: [r["specSHA256"]])):
            contract_export.bundle(root / "out")

    def test_candidate_fingerprint_and_no_overwrite(self):
        with TemporaryDirectory() as tmp, patch.object(sources, "SPEC", Path(tmp)):
            root = sources.SPEC
            current = root / "histories.sha256"
            current.write_bytes(b"original")
            previous = contract.contract_id()
            self.export(root)
            directory = root / "out"
            data = (directory / "histories.sha256").read_bytes()
            self.assertEqual(data, ("1" * 64 + "  example\n").encode())
            self.assertEqual(current.read_bytes(), b"original")
            self.assertEqual(previous, contract.contract_id())
            current.write_bytes(data)
            self.assertNotEqual(previous, contract.contract_id())
            self.assertEqual((directory / "coverage.md").read_text(), contract.contract_id() + "\n")
            with self.assertRaises(ValueError):
                self.export(root)

    def test_changed_source_aborts_export(self):
        with TemporaryDirectory() as tmp, patch.object(sources, "SPEC", Path(tmp)):
            with self.assertRaisesRegex(ValueError, "changed during export"):
                self.export(sources.SPEC, change=True)
            self.assertFalse((sources.SPEC / "out").exists())
