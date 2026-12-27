"""Check process identifiers against raw inserts without driver-generated _ids."""
from bson import Decimal128, Int64

DB = "process_id_probe"


def machine(connection, reset=None, scripting=True):
    options = {} if reset is None else {"oidReset": reset}
    reply = connection.admin.command({"features": 1, **options})
    if scripting:
        assert reply["js"] == {"utf8": True}, reply
    else:
        assert "js" not in reply, reply
    for key in ("oidMachine", "oidMachineOld"):
        if key in reply:
            assert type(reply[key]) is Int64 and 0 <= reply[key] <= 0xffffffff, reply
    return reply["oidMachine"], reply.get("oidMachineOld")


def check(conn, direct=None):
    checks = []
    try:
        db = conn[DB]
        member = direct if direct is not None else conn
        previous, empty = machine(conn)
        assert empty is None
        for flag, changes in [(False, False), (0.0, False), (Decimal128("0"), False), (True, True),
                              (-1, True), (Int64(1), True), (Decimal128(".1"), True)]:
            current, old = machine(conn, flag)
            assert old == (previous if changes else None)
            if not changes:
                assert current == previous
            assert machine(conn) == (current, None)
            checks.append(("features", type(flag).__name__, changes))
            previous = current

        # A router and the embedded member have independent process bytes.
        server, first = machine(member, True)
        endpoint = machine(conn)[0]
        assert machine(member) == (server, None) and first is not None
        assert endpoint == (previous if direct is not None else server)
        sync = db.command({"connPoolSync": 1, "ignored": "legacy"})
        assert sync["ok"] == 1.0 and conn.admin.command("ping")["ok"] == 1.0
        checks.append(("connPoolSync", sync["ok"]))

        requests = [
            {"insert": "items", "documents": [{"kind": "insert"}]},
            {"update": "items", "updates": [{"q": {"kind": "update"}, "u": {"$set": {"n": 1}}, "upsert": True}]},
            {"findAndModify": "items", "query": {"kind": "modify"}, "update": {"$set": {"n": 2}}, "upsert": True},
            {"bulkWrite": 1, "ops": [{"insert": 0, "document": {"kind": "bulk"}}],
             "nsInfo": [{"ns": DB + ".items"}]},
        ]
        for stage, name, kind in [("$out", "copied", "out"), ("$merge", "items", "merge")]:
            requests.append({"aggregate": "items", "cursor": {}, "pipeline": [
                {"$match": {"kind": "insert"}}, {"$project": {"_id": 0, "kind": {"$literal": kind}}}, {stage: name}]})
        for command in requests:
            reply = (conn.admin if "bulkWrite" in command else db).command(command)
            assert not reply.get("writeErrors"), reply
        rows = list(db.items.find()) + list(db.copied.find())
        assert len(rows) == len(requests), rows
        kinds = sorted(row["kind"] for row in rows)
        assert kinds == ["bulk", "insert", "merge", "modify", "out", "update"], kinds
        for row in sorted(rows, key=lambda x: x["kind"]):
            process = int.from_bytes(row["_id"].binary[4:8], "little")
            writer = endpoint if row["kind"] in ("bulk", "insert") else server
            assert process == writer, (row, process, writer)
            checks.append(("generated", row["kind"]))
    finally:
        conn.drop_database(DB)
    return checks
