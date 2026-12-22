"""The focused Rust gate must never expand a filter to historical tests."""

from contextlib import redirect_stdout
import io
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import rust_units


def process(stdout):
    return subprocess.CompletedProcess([], 0, stdout)


class RustSelection(unittest.TestCase):
    def test_exact_filter_in_both_listing_and_execution(self):
        name = rust_units.select([])[0]
        with patch("rust_units.subprocess.run", side_effect=[
                process(f"{name}: test\n"), process(f"test {name} ... ok\n")]) as invoke, redirect_stdout(io.StringIO()):
            rust_units.run([name])
        listing, tests = invoke.call_args_list
        for invocation in (listing, tests):
            args = invocation.args[0]
            self.assertIn("--offline", args)
            self.assertEqual(args[args.index("--") + 1:][:2], ["--exact", name])
        self.assertIn("--list", listing.args[0])
        self.assertNotIn("--list", tests.args[0])

    def test_no_substrings_arbitrary_options_or_unreviewed_names(self):
        with patch("rust_units.subprocess.run") as invoke:
            for case in ("cursor_batch", "--ignored", "other_module::test", ""):
                with self.assertRaises(ValueError):
                    rust_units.run([case])
            invoke.assert_not_called()
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "names"
            for document in ("", "foo", "--list", "a::b\na::b", "z::b\na::c", "a::b\n\n"):
                path.write_text(document)
                with self.assertRaises(ValueError):
                    rust_units.select([], path)

    def test_absent_additional_and_ignored_tests_do_not_pass(self):
        name = rust_units.select([])[0]
        for listing in ("0 tests\n", f"{name}: test\nother::test: test\n"):
            with patch("rust_units.subprocess.run", return_value=process(listing)) as invoke:
                with self.assertRaisesRegex(ValueError, "selection changed"):
                    rust_units.run([name])
                invoke.assert_called_once()
        with patch("rust_units.subprocess.run", side_effect=[
                process(f"{name}: test\n"), process(f"test {name} ... ignored\n")]), redirect_stdout(io.StringIO()):
            with self.assertRaisesRegex(ValueError, "unaccounted"):
                rust_units.run([name])
