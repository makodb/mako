"""Run with python3 scripts/test_s3_sim_cleanup.py in the Moto environment."""

import json
import logging
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch
from uuid import uuid4

from botocore.exceptions import ClientError
from moto.server import ThreadedMotoServer

sys.path.insert(0, str(Path(__file__).resolve().parent))
import s3_sim_cleanup as gc

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "crates" / "mako-test-ports"))
from mako_test_ports import available_port


class Cleanup(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        logging.getLogger("werkzeug").setLevel(logging.ERROR)
        cls.server = ThreadedMotoServer(ip_address="127.0.0.1", port=available_port(), verbose=False)
        cls.server.start()
        cls.addClassCleanup(cls.server.stop)
        cls.endpoint = "http://127.0.0.1:" + str(cls.server.get_host_and_port()[1])
        cls.s3 = gc.client(cls.endpoint)
        cls.addClassCleanup(cls.s3.close)
        cls.bucket = "sim-" + uuid4().hex
        cls.s3.create_bucket(Bucket=cls.bucket)

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.old = "s3-" + uuid4().hex
        self.current = "s3-" + uuid4().hex
        self.namespace = "test/" + uuid4().hex
        self.location = f"{self.endpoint}/{self.bucket}/{self.namespace}"
        self.prefix = f"{self.namespace}/{self.old}/"
        (self.root / "LOCK").touch()
        (self.root / "CURRENT").write_text(self.current)
        for name in [self.old, self.current]:
            (self.root / (name + ".location")).write_text(self.location + "/" + name)
            (self.root / (name + ".lease")).touch()
        for key in ["CLOUDMANIFEST", "IDENTITY", ".rockset/dbid/abc",
                    "MANIFEST-abcd", "000123.sst-abcd"]:
            self.put(key)
        self.live = f"{self.namespace}/{self.current}/CLOUDMANIFEST"
        self.s3.put_object(Bucket=self.bucket, Key=self.live, Body=b"keep")
        self.s3.put_object(Bucket=self.bucket, Key=f"{self.namespace}/{self.current}/IDENTITY",
                           Body=b"keep")

    def put(self, key, data=b"old"):
        self.s3.put_object(Bucket=self.bucket, Key=self.prefix + key, Body=data)

    def retire(self):
        return gc.cleanup(self.root, self.old, grace_seconds=2)

    def delete(self):
        with patch.object(gc.time, "time_ns", return_value=time.time_ns() + 3_000_000_000):
            return gc.cleanup(self.root, self.old, confirm=True)

    def count(self):
        return len(gc.inventory(self.s3, self.bucket, self.prefix))

    def test_explicit_grace_and_idempotent_delete(self):
        with self.assertRaises(FileNotFoundError):
            self.delete()
        self.assertEqual(self.retire(), 5)
        with self.assertRaisesRegex(ValueError, "already retired"):
            self.retire()
        with self.assertRaisesRegex(ValueError, "grace"):
            gc.cleanup(self.root, self.old, confirm=True)
        with self.assertRaisesRegex(ValueError, "confirm"):
            gc.cleanup(self.root, self.old)
        self.assertEqual(self.count(), 5)
        self.assertEqual(self.delete(), 5)
        self.assertEqual(self.delete(), 0)
        self.assertTrue((self.root / (self.old + ".retired")).is_file())
        self.assertEqual(self.s3.head_object(Bucket=self.bucket, Key=self.live)["ContentLength"], 4)

    def test_selector_and_namespace_fences(self):
        for endpoint in ["http://127.0.0.1:99999", "http://127.0.0.1:1@example.org"]:
            with self.assertRaisesRegex(ValueError, "loopback"):
                gc.client(endpoint)
        for candidate in ["", "../" + self.old, self.current, self.old + "/"]:
            with self.assertRaises(ValueError):
                gc.cleanup(self.root, candidate, grace_seconds=1)
        self.retire()
        self.assertEqual(self.count(), 5)
        target = self.root / (self.old + ".location")
        for base in [self.location + "/foreign", self.location.replace("127.0.0.1", "example.org"),
                     self.location + "/../escape", self.location + "?new=1"]:
            target.write_text(f"{base}/{self.old}")
            with self.assertRaises(ValueError):
                self.delete()
        target.unlink()
        target.symlink_to(self.root / (self.current + ".location"))
        with self.assertRaises(OSError):
            self.delete()
        self.assertEqual(self.count(), 5)

    def test_snapshots_transfers_and_inflight_writers_prevent_reclamation(self):
        for attempt in [self.retire, self.delete]:
            for lock in ["LOCK", self.old + ".lease"]:
                with gc.exclusive(self.root / lock), self.assertRaises(BlockingIOError):
                    attempt()
            for name in [self.old, self.current]:
                dirty = self.root / (name + ".dirty")
                dirty.touch()
                with self.assertRaisesRegex(ValueError, "uncertain writer"):
                    attempt()
                dirty.unlink()
            retired = self.root / (self.current + ".retired")
            retired.touch()
            with self.assertRaisesRegex(ValueError, "selected generation is retired"):
                attempt()
            retired.unlink()
            pins = self.root / (self.old + ".pins")
            pins.mkdir(exist_ok=True)
            for consumer in ["reader", "transfer", "compaction", "restore"]:
                pin = pins / consumer
                pin.touch()
                with self.assertRaisesRegex(ValueError, "pinned"):
                    attempt()
                pin.unlink()
            if attempt == self.retire:
                self.retire()
        self.assertEqual(self.count(), 5)

    def test_changed_and_unrecognized_objects_are_rejected(self):
        self.retire()
        self.put("MANIFEST-abcd", b"overwritten")
        with self.assertRaisesRegex(ValueError, "inventory changed"):
            self.delete()
        self.assertEqual(self.count(), 5)
        self.put("unexpected/000123.sst-abcd")
        with self.assertRaisesRegex(ValueError, "unexpected object"):
            self.delete()

    def test_selector_rechecked_after_listing(self):
        self.retire()
        self.s3.put_object(Bucket=self.bucket, Key=self.live, Body=b"")
        with self.assertRaisesRegex(ValueError, "empty selected generation metadata"):
            self.delete()
        self.s3.put_object(Bucket=self.bucket, Key=self.live, Body=b"keep")
        real_inventory = gc.inventory

        def swap(*args):
            objects = real_inventory(*args)
            (self.root / "CURRENT").write_text(self.old)
            return objects

        with patch.object(gc, "inventory", side_effect=swap):
            with self.assertRaisesRegex(ValueError, "selected"):
                self.delete()
        self.assertEqual(self.count(), 5)

    def test_modified_object_after_listing_cannot_be_deleted(self):
        self.retire()
        real_inventory = gc.inventory

        def swap(*args):
            objects = real_inventory(*args)
            self.put(".rockset/dbid/abc", b"changed")
            return objects

        with patch.object(gc, "inventory", side_effect=swap):
            with self.assertRaises(ClientError) as error:
                self.delete()
        self.assertEqual(error.exception.response["ResponseMetadata"]["HTTPStatusCode"], 412)
        self.assertEqual(self.count(), 5)

    def test_kill_after_one_delete_then_retry(self):
        self.retire()
        # Terminate the cleaner process immediately after S3 accepts one delete.
        script = """
import os, time
from pathlib import Path
from unittest.mock import patch
import s3_sim_cleanup as gc
client = gc.client
def interrupt(*args):
    s3 = client(*args)
    delete = s3.delete_object
    def crash(**kwargs):
        delete(**kwargs)
        os._exit(77)
    s3.delete_object = crash
    return s3
gc.client = interrupt
with patch.object(gc.time,'time_ns',return_value=time.time_ns()+3_000_000_000):
    gc.cleanup(Path(%r), %r, confirm=True)
""" % (str(self.root), self.old)
        proc = subprocess.run([sys.executable, "-B", "-c", script], cwd=Path(gc.__file__).parent,
                              timeout=15)
        self.assertEqual(proc.returncode, 77)
        self.assertEqual(self.count(), 4)
        self.assertEqual(self.delete(), 4)
        self.assertEqual(self.count(), 0)

    def test_damaged_record_and_cli_confirmation(self):
        self.retire()
        proc = subprocess.run([sys.executable, gc.__file__, "delete", self.root, self.old],
                              capture_output=True, timeout=5)
        self.assertEqual(proc.returncode, 2)
        marker = self.root / (self.old + ".retired")
        marker.write_text("{")
        with self.assertRaises(json.JSONDecodeError):
            self.delete()
        self.assertEqual(self.count(), 5)


if __name__ == "__main__":
    unittest.main()
