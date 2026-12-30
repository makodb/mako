"""Only reuse the static library Cargo selected for this replication build."""
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import share_rocksdb


class NativeInputs(unittest.TestCase):
    @patch.dict('os.environ', clear=True)
    def test_workspace_profile_overrides_require_separate_builds(self):
        with tempfile.TemporaryDirectory() as tmp:
            manifest = Path(tmp)/'Cargo.toml'
            manifest.with_name('Cargo.lock').write_text(
                '[[package]]\nname = "librocksdb-sys"\nversion = "1.0"\n'
                'source = "registry"\nchecksum = "sha"\n')
            manifest.write_text('[profile.dev.package.sha2]\nopt-level = 3\n')
            self.assertEqual(share_rocksdb.native_inputs(manifest),
                             {('librocksdb-sys', '1.0', 'registry', 'sha')})
            with patch.dict('os.environ', CARGO_PROFILE_TEST_DEBUG='2', CARGO_PROFILE_DEV_DEBUG='0'):
                self.assertFalse(share_rocksdb.native_inputs(manifest))
            for profile in ('[profile.dev]\ndebug = false', '[profile.test]\nopt-level = 1',
                            '[profile.test.package."*"]\ndebug = 1',
                            '[profile.dev.package.librocksdb-sys]\nopt-level = 2'):
                with self.subTest(profile=profile):
                    manifest.write_text(profile + '\n')
                    self.assertFalse(share_rocksdb.native_inputs(manifest))


class RocksDBArchive(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.build = root/'build'
        self.archive = root/'current/librocksdb.a'
        self.archive.parent.mkdir()
        self.archive.write_bytes(b'first')
        self.include = root/'sys/rocksdb/include'
        self.include.mkdir(parents=True)
        package = 'registry#librocksdb-sys@1.0'
        self.events = [
            dict(reason='build-script-executed', package_id=package,
                 out_dir=str(self.archive.parent), linked_libs=['static=rocksdb']),
            dict(reason='compiler-artifact', package_id=package, target={'kind': ['lib']},
                 manifest_path=str(root/'sys/Cargo.toml'), features=['static']),
        ]
        self.pin = {('librocksdb-sys', '1.0', 'registry', 'checksum')}
        self.inputs = self.enterContext(patch.object(share_rocksdb, 'native_inputs', return_value=self.pin))
        self.graph = self.enterContext(patch.object(share_rocksdb.subprocess, 'check_output',
                                                    return_value='librocksdb-sys v1.0 [static]'))

    def test_same_inputs_and_in_place_rebuild(self):
        first = share_rocksdb.share(self.events, self.build)
        self.assertTrue((first/'librocksdb.a').samefile(self.archive))
        self.assertTrue((first/'include').samefile(self.include))
        self.assertEqual(first, share_rocksdb.share(self.events, self.build))
        self.archive.write_bytes(b'second')
        self.assertNotEqual(first, share_rocksdb.share(self.events, self.build))

    def test_different_graph_or_lock_rebuilds_with_cargo(self):
        self.graph.side_effect = [self.graph.return_value, 'librocksdb-sys v1.0 [snappy,static]']
        self.assertIsNone(share_rocksdb.share(self.events, self.build))
        self.graph.side_effect = None
        self.inputs.side_effect = [self.pin, {('librocksdb-sys', '1.0', 'registry', 'other')}]
        self.assertIsNone(share_rocksdb.share(self.events, self.build))
        self.assertFalse(self.build.exists())

    def test_mismatched_runtime_binary_features_prevent_reuse(self):
        def tree(command, text):
            if 'mako-workloads' in command:
                self.assertIn('normal,build', command)
                return 'librocksdb-sys v1.0 [static,zlib]'
            return self.graph.return_value

        self.graph.side_effect = tree
        self.assertIsNone(share_rocksdb.share(self.events, self.build))
        self.assertFalse(self.build.exists())

    def test_ambiguous_or_dynamic_artifact_cannot_be_shared(self):
        with self.assertRaises(ValueError):
            share_rocksdb.share(self.events * 2, self.build)
        self.events[0]['linked_libs'] = ['dylib=rocksdb']
        with self.assertRaises(RuntimeError):
            share_rocksdb.share(self.events, self.build)

    def test_unpinned_source_keeps_cargo_builds(self):
        self.inputs.return_value = {('librocksdb-sys', '1.0', None, None)}
        self.assertIsNone(share_rocksdb.share(self.events, self.build))
        self.graph.assert_not_called()
        self.assertFalse(self.build.exists())
