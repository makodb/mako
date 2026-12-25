"""A candidate matrix must identify the manifest it will be installed with."""

from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import contract
import contract_export
import sources


class ExportBundle(unittest.TestCase):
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
