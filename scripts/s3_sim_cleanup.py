#!/usr/bin/env python3
"""Offline reclamation for a private loopback S3 simulator.

Stop the node, all import/export tasks and every writer. Each DB, snapshot or
copy must hold its generation lease until all requests settle. Never use this
tool with an external endpoint, a shared namespace or a live cluster.

  python3 scripts/s3_sim_cleanup.py retire DATA.mako s3-<32hex> --grace-seconds 3600
  python3 scripts/s3_sim_cleanup.py delete DATA.mako s3-<32hex> --confirm

Retirement is irreversible and records the exact object inventory. Only the
second operation deletes data. Repeat it after an interrupted deletion.
Keep the retirement record permanently to prevent generation reuse.
"""

import argparse
from contextlib import closing, contextmanager
import fcntl
import json
import os
from pathlib import Path
import re
import stat
import sys
import tempfile
import time


GENERATION = re.compile(r"s3-[a-f0-9]{32}")
LOCATION = re.compile(
    r"(http://127\.0\.0\.1:([1-9][0-9]{0,4}))/([a-z0-9-]{3,63})/"
    r"([a-zA-Z0-9_-]+(?:/[a-zA-Z0-9_-]+)*)/(s3-[a-f0-9]{32})"
)
# Fail closed if an unrecognized client is using this generation.
OBJECT = re.compile(
    r"IDENTITY|CLOUDMANIFEST|MANIFEST-[0-9a-f]+|[0-9]+\.sst-[0-9a-f]+"
    r"|\.rockset/dbid/[a-zA-Z0-9-]+"
)
NANOSECONDS = 1_000_000_000


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def read(path):
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK),
                   "r", encoding="ascii") as f:
        require(stat.S_ISREG(os.fstat(f.fileno()).st_mode),
                f"expected a regular file at {path}")
        return f.read()


@contextmanager
def exclusive(path):
    with os.fdopen(os.open(path, os.O_RDWR | os.O_NOFOLLOW | os.O_NONBLOCK),
                   "r+b") as f:
        info = os.fstat(f.fileno())
        require(stat.S_ISREG(info.st_mode), f"expected a regular lock at {path}")
        fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield info


def location(root, generation):
    require(GENERATION.fullmatch(generation), "invalid generation")
    value = read(root / f"{generation}.location")
    parsed = LOCATION.fullmatch(value)
    require(parsed and int(parsed[2]) <= 65535 and parsed[5] == generation,
            "expected a loopback location for the exact generation")
    return parsed[1], parsed[3], parsed[4]


def exists(path):
    # A dangling symlink is still a marker. Other I/O errors must propagate.
    try:
        path.lstat()
    except FileNotFoundError:
        return False
    return True


def save_record(path, record):
    # The control lock excludes other owners. Link instead of replacing old
    # evidence, even in the event of an accidental second retirement.
    with tempfile.NamedTemporaryFile(dir=path.parent, mode="w", encoding="ascii") as f:
        json.dump(record, f, sort_keys=True)
        f.flush()
        os.fsync(f.fileno())
        os.link(f.name, path)
    fd = os.open(path.parent, os.O_DIRECTORY | os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def client(endpoint):
    import boto3
    from botocore.config import Config

    loopback = re.fullmatch(r"http://127\.0\.0\.1:([1-9][0-9]{0,4})", endpoint)
    require(loopback and int(loopback[1]) <= 65535, "expected a loopback simulator")
    config = Config(
        proxies={}, ignore_configured_endpoint_urls=True,
        s3={"addressing_style": "path"}, retries={"max_attempts": 0},
        connect_timeout=2, read_timeout=5,
    )
    s3 = boto3.client("s3", endpoint_url=endpoint, region_name="us-east-1",
                      aws_access_key_id="simulation", aws_secret_access_key="simulation",
                      config=config)

    def check_endpoint(request, **kwargs):
        require(request.url.startswith(endpoint + "/"),
                "simulator client tried to leave loopback")

    s3.meta.events.register("before-send.s3", check_endpoint)
    return s3


def inventory(s3, bucket, prefix):
    result = {}
    pages = s3.get_paginator("list_objects_v2").paginate(Bucket=bucket, Prefix=prefix)
    for page in pages:
        for entry in page.get("Contents", []):
            key = entry["Key"]
            require(key.startswith(prefix) and OBJECT.fullmatch(key[len(prefix):]),
                    "unexpected object in the retired generation")
            require(key not in result and entry.get("ETag"), "ambiguous inventory")
            result[key] = [entry["ETag"], entry["Size"]]
    return result


def cleanup(root, generation, *, grace_seconds=None, confirm=False):
    """Retire, or delete if explicitly confirmed. Return the object count."""
    require(GENERATION.fullmatch(generation), "invalid generation")
    require((confirm is True and grace_seconds is None) or
            (not confirm and type(grace_seconds) is int and grace_seconds >= 1),
            "choose retirement with a positive grace or explicitly confirm deletion")
    root = root.resolve(strict=True)
    marker = root / f"{generation}.retired"
    locks = [root / "LOCK", root / f"{generation}.lease"]
    with exclusive(locks[0]) as db_lock, exclusive(locks[1]) as lease:
        scope = location(root, generation)
        endpoint, bucket, namespace = scope
        prefix = f"{namespace}/{generation}/"
        selected = read(root / "CURRENT")

        def check_offline():
            for path, inode in zip(locks, [db_lock, lease]):
                require(os.path.samestat(path.lstat(), inode), "lock was replaced")
            current = read(root / "CURRENT")
            require(current != generation, "generation is selected")
            require(current == selected, "selector changed")
            require(location(root, current) == scope and location(root, generation) == scope,
                    "generation locations disagree")
            require(not exists(root / f"{current}.retired"), "selected generation is retired")
            require(not any(exists(root / f"{name}.dirty") for name in (generation, current)),
                    "uncertain writer")
            pins = root / f"{generation}.pins"
            require(not exists(pins) or (not pins.is_symlink() and not any(pins.iterdir())),
                    "pinned generation")

        def check_replacement(s3):
            # Operators must verify recovery separately. At a minimum, refuse
            # cleanup if the selected generation's remote metadata disappeared.
            for key in ("IDENTITY", "CLOUDMANIFEST"):
                entry = s3.head_object(Bucket=bucket, Key=f"{namespace}/{selected}/{key}")
                require(entry["ContentLength"] > 0, "empty selected generation metadata")

        check_offline()
        if not confirm:
            require(not exists(marker), "already retired")
            with closing(client(endpoint)) as s3:
                objects = inventory(s3, bucket, prefix)
                check_replacement(s3)
            check_offline()
            require(prefix + "CLOUDMANIFEST" in objects and prefix + "IDENTITY" in objects,
                    "missing generation metadata")
            save_record(marker, {
                "version": 1, "location": f"{endpoint}/{bucket}/{prefix}",
                "objects": objects, "retired_ns": time.time_ns(),
                "grace_seconds": grace_seconds,
            })
            return len(objects)

        evidence = read(marker)
        record = json.loads(evidence)
        require(record["version"] == 1 and
                record["location"] == f"{endpoint}/{bucket}/{prefix}",
                "retirement belongs to another generation")
        interval, start = record["grace_seconds"], record["retired_ns"]
        require(type(interval) is int and interval >= 1 and type(start) is int and
                start > 0 and time.time_ns() >= start + interval * NANOSECONDS,
                "retirement grace has not elapsed")
        original = record["objects"]
        require(prefix + "CLOUDMANIFEST" in original and prefix + "IDENTITY" in original,
                "incomplete retirement evidence")
        with closing(client(endpoint)) as s3:
            remaining = inventory(s3, bucket, prefix)
            # Missing keys can be the result of an interrupted prior deletion.
            # A new key, modified metadata or an overwritten SST invalidates it.
            require(all(original.get(k) == v for k, v in remaining.items()),
                    "retired inventory changed")
            check_replacement(s3)
            require(read(marker) == evidence, "retirement evidence changed")
            check_offline()
            for key, (etag, _) in remaining.items():
                check_offline()
                s3.delete_object(Bucket=bucket, Key=key, IfMatch=etag)
            require(not inventory(s3, bucket, prefix), "incomplete deletion")
        return len(remaining)


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="action", required=True)
    for action in ("retire", "delete"):
        cmd = commands.add_parser(action)
        cmd.add_argument("control", type=Path)
        cmd.add_argument("generation")
        if action == "retire":
            cmd.add_argument("--grace-seconds", type=int, default=3600)
        else:
            cmd.add_argument("--confirm", action="store_true", required=True)
    args = parser.parse_args()
    from botocore.exceptions import BotoCoreError, ClientError

    try:
        count = cleanup(args.control, args.generation,
                        grace_seconds=getattr(args, "grace_seconds", None),
                        confirm=getattr(args, "confirm", False))
    except (OSError, ValueError, TypeError, KeyError, BotoCoreError, ClientError) as error:
        print(f"cleanup stopped: {error}", file=sys.stderr)
        return 1
    print(f"{args.action} {args.generation} ({count} objects)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
