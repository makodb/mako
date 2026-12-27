"""Run one deprecated public collection method in an isolated interpreter."""

import hashlib
import json
from pathlib import Path
import subprocess
import sys


RELEASE = {
    "version": "3.13.0",
    "url": ("https://files.pythonhosted.org/packages/7e/6b/"
            "6d79a93c0a6b9c02798f86e35a6f37e568624be6194bf96eef2281a9d66b/"
            "pymongo-3.13.0-cp311-cp311-manylinux_2_17_x86_64.manylinux2014_x86_64.whl"),
    "sha256": "e6f8191a282ef77e526f8f8f63753a437e4aa4bc78f5edd8b6b6ed0eaebd5363",
}


def prepare(directory, offline):
    import sources
    name = Path(RELEASE["url"]).name
    wheel = sources.obtain(sources.CACHE / "map-helper" / name, RELEASE["url"], RELEASE["sha256"], offline)
    copy = Path(directory) / name
    with copy.open("xb") as stream:
        stream.write(wheel.read_bytes())
    copy.chmod(0o400)
    return copy


def invoke(wheel, port, req):
    if not isinstance(wheel, Path) or type(port) is not int or not 0 < port < 65536:
        raise ValueError("missing public method driver or invalid port")
    payload = {"port": port, **{k: req[k] for k in ("database", "collection", "arguments")}}
    try:
        call = subprocess.run([sys.executable, "-I", "-B", "-S", __file__, str(wheel)],
                              input=json.dumps(payload), capture_output=True, check=True,
                              text=True, timeout=45)
    except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as error:
        raise ValueError("isolated map-reduce method failed") from error
    return json.loads(call.stdout)


def observe(wheel, req):
    if hashlib.sha256(wheel.read_bytes()).hexdigest() != RELEASE["sha256"]:
        raise ValueError("unverified map-reduce archive")
    # zipimport reads Python files only. Do not extract or load the
    # archive's extensions, or share module state with the main runner.
    sys.path.insert(0, str(wheel))
    import bson
    import pymongo
    from bson.code import Code
    from pymongo.errors import WriteConcernError

    if (any(not m.__file__.startswith(str(wheel) + "/") or m.has_c() for m in (bson, pymongo))
            or pymongo.version != RELEASE["version"]):
        raise ValueError("wrong map-reduce driver")
    args = req["arguments"]
    with pymongo.MongoClient("127.0.0.1", req["port"], directConnection=True,
                             serverSelectionTimeoutMS=10000, socketTimeoutMS=10000) as client:
        collection = client[req["database"]][req["collection"]]
        try:
            collection.map_reduce(Code(args["map"]["$code"]), Code(args["reduce"]["$code"]), args["out"])
            return "success"
        except WriteConcernError as error:
            return {"writeConcern": error.code}


if __name__ == "__main__":
    print(json.dumps(observe(Path(sys.argv[1]), json.load(sys.stdin))))
