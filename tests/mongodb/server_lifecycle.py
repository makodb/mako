"""Exercise successful shutdown exclusively on disposable listener processes."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile

from pymongo.errors import AutoReconnect, NetworkTimeout


def server_lifecycle(_addresses, client):
    from integration import mako_server, process, wait_ready

    target = Path(os.environ["CARGO_TARGET_DIR"])
    paths = json.loads((target / "mongo-tools/paths.json").read_text())
    binary = target / "debug/mako-mongodb"

    @contextmanager
    def listener(data, log, reference):
        if not reference:
            with mako_server(binary, data, log, include_child=True) as (address, _, child):
                yield address, child
            return
        with socket.socket() as reservation:
            reservation.bind(("127.0.0.1", 0))
            port = reservation.getsockname()[1]
        address = f"127.0.0.1:{port}"
        with process([paths["mongod"], "--dbpath", str(data), "--port", str(port),
                      "--bind_ip", "127.0.0.1", "--nounixsocket"],
                     stdout=log, stderr=subprocess.STDOUT) as child:
            wait_ready(address, child)
            with client(address) as conn:
                assert conn.admin.command("serverStatus")["pid"] == child.pid
            yield address, child

    for reference in (False, True):
        with tempfile.TemporaryDirectory(prefix="shutdown-standalone-") as root:
            data = Path(root) / "data"
            data.mkdir()
            for run, options in enumerate([{"force": True, "timeoutSecs": 0}, {}, {"timeoutSecs": 1}]):
                with (Path(root) / f"{run}.log").open("w") as log, listener(data, log, reference) as (address, child):
                    with client(address) as conn:
                        coll = conn.shutdown_check.items
                        if run == 0:
                            coll.create_index("n", unique=True)
                        else:
                            assert "n_1" in coll.index_information()
                            assert conn.admin.command("fsyncUnlock", check=False)["code"] == 20
                        assert coll.count_documents({}) == run
                        coll.insert_one({"_id": run, "n": 123 + run})
                        if run == 0:
                            assert conn.admin.command({"fsync": 1, "lock": True})["lockCount"] == 1
                        assert child.poll() is None
                        try:
                            conn.admin.command({"shutdown": 1, **options})
                        except NetworkTimeout:
                            raise
                        except AutoReconnect:
                            pass
                        else:
                            raise AssertionError("shutdown returned a normal command response")
                        assert child.wait(timeout=15) == 0
    return 3
