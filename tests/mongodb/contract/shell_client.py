"""Call a documented collection method in an isolated, pinned mongosh process."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile

from mongo80 import shard_analysis
import sources

RELEASE = {
    "version": "2.14.4",
    "url": "https://github.com/mongodb-js/mongosh/releases/download/v2.14.4/mongosh-2.14.4-linux-x64.tgz",
    "sha256": "1af802ab2bc0230487001d1920fd7ef36bce7088812958e24e84d2b42e36c81d",
}

MARKER = "MAKO_METHOD_RESULT "
PROGRAM = r"""
disableTelemetry();
const input = JSON.parse(process.env.MAKO_SHELL_CALL);
const dbx = connect("mongodb://127.0.0.1:" + input.port + "/" + input.database +
                    "?directConnection=true&retryReads=false&retryWrites=false" +
                    "&serverSelectionTimeoutMS=5000&socketTimeoutMS=30000");
const collection = dbx.getCollection(input.collection);
let output;
try {
    const result = collection.analyzeShardKey(input.analyzeShardKey, input.opts);
    if (result.ok === 0 && Number.isInteger(result.code)) {
        output = {success: false, serverError: result.code};
    } else {
        output = {success: true, metrics: result.keyCharacteristics};
    }
} catch (error) {
    if (error.name !== "MongoServerError" || !Number.isInteger(error.code)) throw error;
    output = {success: false, serverError: error.code};
}
print("MAKO_METHOD_RESULT " + EJSON.stringify(output, {relaxed: true}));
"""


def prepare(directory, offline):
    version = RELEASE["version"]
    cache = sources.CACHE.parent / "mongo-tools" / f"mongosh-{version}.archive"
    archive = sources.obtain(cache, RELEASE["url"], RELEASE["sha256"], offline)
    binary = Path(directory) / "mongosh"
    with tarfile.open(archive, "r:gz") as bundle:
        member = bundle.getmember(f"mongosh-{version}-linux-x64/bin/mongosh")
        if not member.isfile():
            raise ValueError("shell executable must be a regular file")
        with bundle.extractfile(member) as src, binary.open("xb") as dst:
            shutil.copyfileobj(src, dst)
    binary.chmod(0o500)
    return binary


def invoke(binary, port, step):
    if (type(port) is not int or not 0 < port < 65536 or type(step) is not shard_analysis.Analyze
            or not any(step == h.steps[2] for h in shard_analysis.histories())):
        raise ValueError("unknown collection method invocation")
    with tempfile.TemporaryDirectory(prefix="mongo-shell-") as home:
        env = {"HOME": home, "PATH": os.defpath, "DO_NOT_TRACK": "1", "MONGOSH_DISABLE_TELEMETRY": "1",
               "MAKO_SHELL_CALL": json.dumps({**step.request, "port": port}, allow_nan=False)}
        try:
            result = subprocess.run([str(binary), "--nodb", "--norc", "--quiet", "--eval", PROGRAM],
                                    stdin=subprocess.DEVNULL, capture_output=True, text=True,
                                    env=env, timeout=45, cwd=home)
        except subprocess.TimeoutExpired as exc:
            raise ValueError("collection method timed out") from exc
    if result.returncode:
        raise ValueError(f"collection method process failed ({result.returncode}) {result.stderr[:240]}")
    rows = [s[len(MARKER):] for s in result.stdout.splitlines() if s.startswith(MARKER)]
    if len(rows) != 1:
        raise ValueError("expected one collection method result")
    observation = json.loads(rows[0])
    if type(observation) is not dict:
        raise ValueError("missing collection method response")
    return observation
