"""Separate BSON observations from the C driver's default structured output."""

import json
from pathlib import Path
import subprocess
import tempfile

import bsoncodec
from mongo80 import log_output as model
from mongo80.terms import same_pattern


PREFIX = b"MONGODB_LOG "
SENTINEL = b"prior contents\n"


def fields(pairs):
    value = dict(pairs)
    if len(value) != len(pairs):
        raise ValueError("duplicate structured field")
    return value


def record(line):
    if not line.startswith(PREFIX):
        raise ValueError("unexpected structured output")
    level, component, raw = line[len(PREFIX):].decode().split(" ", 2)
    document = json.loads(raw, object_pairs_hook=fields)
    if type(document) is not dict:
        raise ValueError("expected structured record")
    for key in ("command", "reply"):
        if key in document:
            if type(document[key]) is not str:
                raise ValueError("expected serialized command or reply")
            document[key] = json.loads(document[key], object_pairs_hook=fields)
    return {"level": level, "component": component, "entry": document}


def records(data):
    if data and not data.endswith(b"\n"):
        raise ValueError("incomplete structured line")
    return [record(line) for line in data.splitlines()]


def diagnostic(data):
    prefix = b"WARNING mongoc: Failed to open log file 'unavailable' with error: '"
    suffix = b"'. Logging to stderr instead."
    if data.startswith(prefix):
        warning, newline, tail = data.partition(b"\n")
        if not newline or not warning.endswith(suffix) or len(warning) <= len(prefix) + len(suffix):
            raise ValueError("invalid log destination warning")
        return True, records(tail)
    return False, records(data)


def frames(data, count):
    # A legal result starts with a BSON size. The four-byte prefix MONG
    # cannot be a size in the permitted range. Never split inside BSON.
    reader = bsoncodec.Reader(data)
    values, lines = [], []
    while reader.pos != reader.end:
        if data.startswith(PREFIX, reader.pos):
            end = data.find(b"\n", reader.pos)
            if end < 0:
                raise ValueError("incomplete structured stdout")
            lines.append(record(data[reader.pos:end]))
            reader.pos = end + 1
        else:
            values.append(reader.document())
    if len(values) != count:
        raise ValueError("incomplete C log observations")
    return values, lines


def capture(binary, uri, plan, env, batch, timeout):
    if not any(same_pattern(plan, p) for p in model.histories()):
        raise ValueError("unregistered structured output program")
    env = {k: v for k, v in env.items() if not k.startswith("MONGODB_LOG_")}
    env["MONGODB_LOG_ALL"] = "off"
    env["MONGODB_LOG_COMMAND"] = plan.level
    if plan.path is not None:
        env["MONGODB_LOG_PATH"] = plan.path
    with tempfile.TemporaryDirectory() as root:
        target = Path(root) / model.FILE
        (Path(root) / model.BLOCKED).mkdir()
        if plan.existing:
            target.write_bytes(SENTINEL)
        result = subprocess.run([Path(binary).resolve(), uri], input=b"".join(batch), cwd=root,
                                capture_output=True, env=env, timeout=timeout, check=True)
        values, out = frames(result.stdout, len(plan.steps))
        data = target.read_bytes() if target.exists() else b""
        if plan.existing:
            if not data.startswith(SENTINEL):
                raise ValueError("lost preceding log contents")
            data = data[len(SENTINEL):]
        if set(p.name for p in Path(root).iterdir()) - {model.FILE, model.BLOCKED}:
            raise ValueError("unexpected log destination")
        position, = (i for i, step in enumerate(plan.steps) if step.command)
        warned, err = diagnostic(result.stderr)
        values[position]["logOutput"] = {"stdout": out, "stderr": err, "warned": warned,
                                         "fileExists": target.exists(), "file": records(data)}
        return values
