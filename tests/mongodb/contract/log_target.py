"""Observe files only inside a newly created, unauthenticated log deployment."""

import os
import stat
import time

import wire

from mongo80 import query_logs, query_telemetry, replica, rotation
from mongo80.terms import Violation


def ready(deployment):
    # A bound TCP port can accept a connection while startup is still
    # initializing the log. Require application readiness on every target.
    if deployment.profile not in rotation.MODES:
        raise ValueError("unexpected log deployment")
    with wire.connect(deployment.port) as connection:
        wire.exchange(connection, 1, rotation.readiness(), {})


def capture(deployment):
    if deployment.profile not in rotation.MODES and deployment.profile not in (replica.CERTS, query_telemetry.PROFILE):
        raise ValueError("log observation requires a private logging deployment")
    logs = {}
    remaining = 16 * 1024 * 1024
    for path in deployment.data.glob(rotation.ACTIVE + "*"):
        if path.is_symlink() or not path.is_file():
            raise Violation("unexpected private log type")
        with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as stream:
            info = os.fstat(stream.fileno())
            if not stat.S_ISREG(info.st_mode):
                raise Violation("unexpected private log type")
            content = stream.read(remaining + 1)
        remaining -= len(content)
        if remaining < 0:
            raise Violation("private rotation log exceeded the observation limit")
        logs[path.name] = rotation.Log((info.st_dev, info.st_ino), content)
    return rotation.Snapshot(logs, time.time())


def query_events(deployment, step, reply):
    if deployment.profile != query_telemetry.PROFILE or type(step) is not query_logs.Observe:
        raise ValueError("query log observation requires a private sampling deployment")
    snapshot = capture(deployment)
    if set(snapshot.files) != {rotation.ACTIVE}:
        raise Violation("missing or rotated statistics log")
    query_logs.verify(step, reply["log"], snapshot.files[rotation.ACTIVE].content)


def prepare(deployment, step):
    before = capture(deployment)
    if "log.reopen" in step.rules:
        if deployment.profile != rotation.REOPEN or set(before.files) != {rotation.ACTIVE}:
            raise Violation("expected a single active file for external rotation")
        (deployment.data / rotation.ACTIVE).rename(deployment.data / rotation.ARCHIVE)
    return before


def after(deployment, step, connection):
    if {"log.preview", "log.diagnostic", "option.rotation_files"}.intersection(step.rules):
        # A round trip on the same socket places the file read after the
        # operation's completion logging. This barrier earns no credit.
        wire.exchange(connection, 1001, rotation.readiness(), {})
    return capture(deployment)
