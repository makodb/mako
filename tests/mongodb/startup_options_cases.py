"""Check getCmdLineOpts response fields against each process's own flags."""
from bson import BSON, Int64
from connection_diagnostic_cases import requests
from connection_diagnostic_wire_cases import requests as wire_requests
from transaction_command_raw_cases import wire_command
from transaction_generic_wire_cases import exchange


def normalize(data, reference):
    if not data[4:].startswith(b"\x04argv\0"):
        return data.hex()
    reply = BSON(data).decode()
    assert list(reply) == ["argv", "parsed", "ok"] and reply["ok"] == 1.0
    argv, parsed = reply["argv"], reply["parsed"]
    assert isinstance(argv, list) and all(isinstance(s, str) for s in argv)
    assert argv[0].endswith("/mongod" if reference else "/mako-mongodb")
    storage = {"dbPath": argv[argv.index("--dbpath") + 1]}
    if reference:
        net = {"bindIp": argv[argv.index("--bind_ip") + 1], "port": int(argv[argv.index("--port") + 1]),
               "unixDomainSocket": {"enabled": False}}
        assert "--nounixsocket" in argv
    else:
        host, port = argv[argv.index("--bind") + 1].rsplit(":", 1)
        net = {"bindIp": host, "port": int(port)}
    assert net["bindIp"] == "127.0.0.1" and storage["dbPath"]
    assert BSON.encode(parsed) == BSON.encode({"net": net, "storage": storage}), parsed
    return "startup"


def startup_options(addresses, client):
    cases = list(requests(("getCmdLineOpts",)))
    frames = list(wire_requests(("getCmdLineOpts",)))
    expected = None
    for address in reversed(addresses):
        actual = []
        reference = expected is None
        with client(address) as connection:
            expected_startup = connection.admin.command("getCmdLineOpts")
            assert normalize(BSON.encode(expected_startup), reference) == "startup"
        for case, command in cases:
            data = wire_command(address, command)
            normalized = normalize(data, reference)
            if normalized == "startup":
                assert BSON.encode(expected_startup) == data
            elif len(case) > 3 and case[1:3] == ["admin", "maxTimeMS"]:
                deadline = BSON(command).decode()["maxTimeMS"]
                if type(deadline) in (int, Int64) and deadline > 0:
                    assert data == BSON.encode({"ok": 0.0, "errmsg": "operation exceeded time limit",
                                                "code": 50, "codeName": "MaxTimeMSExpired"})
                    normalized = "startup"
            actual.append(normalized)
        for _, frame in frames:
            result = exchange(address, frame)
            actual.append({"closed": result["closed"], "replies": [
                {**r, "reply": normalize(bytes.fromhex(r["reply"]), reference)} for r in result["replies"]]})
        if expected is not None:
            differences = [(case, left, right) for (case, _), left, right in zip(cases + frames, actual, expected, strict=True)
                           if left != right]
            assert not differences, (len(differences), differences[:3])
        expected = actual
    return len(cases) + len(frames) + 1
