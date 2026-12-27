"""Compare disposable MongoDB and Mako deployments with authorization enabled."""
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import socket
import tempfile

from bson import Binary, Int64
from pymongo import MongoClient
from pymongo.errors import OperationFailure

from integration import client, process, wait_ready

DB = "authz_test"
PWD = "example-only"
ADMIN = {"createUser": "bootstrap", "pwd": PWD, "roles": ["root"]}
READ = {"role": "read", "db": DB}
COLL = {"db": DB, "collection": "visible"}


def login(addr, user="bootstrap", db="admin"):
    return MongoClient(addr, username=user, password=PWD, authSource=db,
                       maxPoolSize=1, retryWrites=False, directConnection=True,
                       serverSelectionTimeoutMS=5000, socketTimeoutMS=30000)


def command(db, request):
    try:
        return db.command(request)
    except OperationFailure as error:
        return error.details


def expect_denied(db, request):
    result = command(db, request)
    assert result.get("code") == 13, (next(iter(request)), result.get("code"))


def query(pipeline, source="visible"):
    return {"aggregate": source, "pipeline": pipeline, "cursor": {}}


def grant(root, user, roles, db=DB):
    root[db].command({"createUser": user, "pwd": PWD, "roles": roles})


def matrix(rows, addr, root):
    """Compare command outcomes, including parser errors that precede access checks."""
    local = [
        {"find": "c"}, {"insert": "c", "documents": [{"x": 1}]}, query([], "c"),
        query([{"$documents": [{"a": 1}]}], 1), {"rolesInfo": 1}, {"usersInfo": 1}, {"drop": "c"},
        {"delete": "c", "deletes": []}, {"listIndexes": "c"}, {"getMore": Int64(1), "collection": "c"},
        {"distinct": "c", "key": "x"}, {"dbStats": 1}, {"count": "system.users"}, {"find": "system.js"},
        {"find": "system.profile"}, {"usersInfo": "reader"}, {"rolesInfo": "read"}, {"listCollections": 1},
        query([{"$out": "x"}], "c"), {"create": "empty"}, {"drop": "empty"}, {"profile": -1},
        {"collStats": "c"}, {"validate": "c"}, {"dbHash": 1},
        {"listCollections": 1, "nameOnly": True, "authorizedCollections": True},
        {"listCollections": 1, "authorizedCollections": True}, {"listCollections": 1, "nameOnly": True},
        query([{"$listSessions": {}}], 1), query([{"$listLocalSessions": {}}], 1),
        query([{"$listCatalog": {}}], "c"),
    ]
    admin = [
        {"serverStatus": 1}, {"listDatabases": 1}, {"listDatabases": 1, "authorizedDatabases": False},
        {"listDatabases": 1, "authorizedDatabases": True}, {"startSession": 1}, {"currentOp": 1},
        {"currentOp": 1, "$ownOps": True}, {"getLog": "global"}, {"hostInfo": 1},
        {"getParameter": 1, "allowDiskUseByDefault": 1}, {"usersInfo": 1}, {"refreshSessions": []},
        {"killCursors": "c", "cursors": [Int64(124)]}, {"killSessions": []}, {"rolesInfo": "root"},
        {"whatsmyuri": 1}, {"getCmdLineOpts": 1}, {"getClusterParameter": "*"},
        query([{"$listCatalog": {}}, {"$limit": 1}], 1),
    ]
    for user, roles in [
        ("empty", []), ("reader", ["read"]), ("writer", ["readWrite"]), ("adminr", ["dbAdmin"]),
        ("users", ["userAdmin"]), ("owner", ["dbOwner"]), ("monitor", [{"role": "clusterMonitor", "db": "admin"}]),
    ]:
        root[DB].c.insert_one({"v": 1})
        grant(root, user, roles)
        with login(addr, user, DB) as conn:
            for db, cases in [(conn[DB], local), (conn.admin, admin)]:
                for i, spec in enumerate(cases):
                    key = f"{user}-{db.name}-{i}-{next(iter(spec))}"
                    rows[key] = command(db, spec).get("code", 0)


def storage_catalog(rows, addr, root):
    local = query([{"$listCatalog": {}}], "visible")
    global_list = query([{"$listCatalog": {}}, {"$match": {"db": DB}}], 1)
    for i, name in enumerate(["readAnyDatabase", "backup", "clusterAdmin", "root"]):
        user = f"catalog{i}"
        grant(root, user, [name], "admin")
        with login(addr, user, "admin") as conn:
            rows[f"{user}-local"] = command(conn[DB], local).get("code", 0)
            rows[f"{user}-admin"] = command(conn.admin, global_list).get("code", 0)
    for i, actions in enumerate([["find"], ["listCollections"], ["listIndexes"],
                                 ["listCollections", "listIndexes"]]):
        user = f"metadata{i}"
        privileges = [{"resource": {"db": DB, "collection": "visible"}, "actions": actions}]
        root[DB].command({"createRole": user, "roles": [], "privileges": privileges})
        grant(root, user, [user])
        with login(addr, user, DB) as conn:
            rows[f"{user}-local"] = command(conn[DB], local).get("code", 0)
            rows[f"{user}-admin"] = command(conn.admin, global_list).get("code", 0)
            expect_denied(conn[DB], query([{"$listCatalog": {}}], "hidden"))


def user_admin(rows, addr, root):
    for name, roles in [("reader", [READ]), ("users", ["userAdmin"]), ("empty", []),
                        ("manager", [{"role": "userAdminAnyDatabase", "db": "admin"}])]:
        if name == "manager":
            grant(root, name, roles)
        other = f"managed-{name}"
        with login(addr, name, DB) as conn:
            d = conn[DB]
            fields = [
                {"usersInfo": name, "showCredentials": True}, {"usersInfo": name, "showPrivileges": True},
                {"rolesInfo": roles}, {"updateUser": name, "customData": {"a": 1}},
                {"createUser": other, "pwd": PWD, "roles": ["read"]},
                {"grantRolesToUser": other, "roles": [{"role": "root", "db": "admin"}]},
                {"grantRolesToUser": other, "roles": ["readWrite"]},
                {"updateUser": other, "roles": ["read"]}, {"revokeRolesFromUser": other, "roles": ["read"]},
                {"dropUser": other}, {"createRole": other, "privileges": [], "roles": ["read"]},
                {"updateRole": other, "roles": ["readWrite"]}, {"dropRole": other},
            ]
            for i, spec in enumerate(fields):
                rows[f"manage-{name}-{i}-{next(iter(spec))}"] = command(d, spec).get("code", 0)
            if name == "users":
                expect_denied(d, {"updateUser": "reader", "roles": [{"role": "root", "db": "admin"}]})


def privileges(rows, addr, root):
    d = root[DB]
    d.visible.insert_many([{"_id": i} for i in range(4)])
    d.hidden.insert_one({"_id": 1, "private": "restricted"})
    root.outside.hidden.insert_one({"_id": 2})
    d.command({"create": "public_view", "viewOn": "hidden", "pipeline": [{"$project": {"_id": 1}}]})
    d.command({"createRole": "narrow", "privileges": [
        {"resource": COLL, "actions": ["find", "update"]},
        {"resource": {**COLL, "collection": "public_view"}, "actions": ["find"]},
    ], "roles": []})
    grant(root, "narrow", ["narrow"])
    with login(addr, "narrow", DB) as conn:
        limited = conn[DB]
        assert limited.visible.count_documents({}) == 4
        assert list(limited.public_view.find()) == [{"_id": 1}]
        names = limited.command({"listCollections": 1, "authorizedCollections": True, "nameOnly": True})
        rows["visible-collections"] = sorted(v["name"] for v in names["cursor"]["firstBatch"])
        assert rows["visible-collections"] == ["public_view", "visible"]
        rows["visible-databases"] = sorted(conn.list_database_names())
        assert rows["visible-databases"] == [DB]
        lookup = {"$lookup": {"from": "hidden", "as": "x", "pipeline": []}}
        union = {"$unionWith": "hidden"}
        for i, spec in enumerate([
            {"find": "hidden"}, {"count": "hidden"}, {"distinct": "hidden", "key": "private"},
            {"find": "system.views"}, {"listCollections": 1}, {"listIndexes": "visible"},
            {"explain": {"find": "hidden"}}, {"explain": query([lookup])},
            {"insert": "visible", "documents": [{"x": 1}]},
            {"delete": "visible", "deletes": [{"q": {}, "limit": 0}]},
            {"update": "visible", "updates": [{"q": {"_id": 99}, "u": {"$set": {"x": 1}}, "upsert": True}]},
            {"update": "visible", "updates": [{"q": {}, "u": {"$set": {"x": 1}}}], "bypassDocumentValidation": True},
            query([lookup]), query([union]), query([{"$facet": {"other": [lookup]}}]),
            query([{"$lookup": {"from": "visible", "as": "x", "pipeline": [union]}}]),
            query([{"$graphLookup": {"from": "hidden", "startWith": "$_id", "connectFromField": "_id",
                                     "connectToField": "_id", "as": "related"}}]),
            query([{"$out": "hidden"}]), query([{"$merge": {"into": {"db": "outside", "coll": "hidden"}}}]),
            {"drop": "visible"}, {"createIndexes": "visible", "indexes": [{"name": "x_1", "key": {"x": 1}}]},
        ]):
            expect_denied(limited, spec)
            rows[f"denied-{i}"] = 13
        expect_denied(conn.outside, {"find": "hidden"})
        expect_denied(conn.admin, {"listDatabases": 1, "authorizedDatabases": False})
        expect_denied(conn.admin, query([{"$currentOp": {"allUsers": True}}], 1))
        expect_denied(conn.admin, query([{"$listLocalSessions": {"allUsers": True}}], 1))
        expect_denied(conn.admin, {"killAllSessions": []})
        assert limited.visible.update_one({"_id": 0}, {"$set": {"changed": True}}).matched_count == 1
        assert d.visible.count_documents({"changed": True}) == 1
        assert d.visible.count_documents({"x": 1}) == 0
        assert d.hidden.find_one() == {"_id": 1, "private": "restricted"}
        assert list(root.outside.hidden.find()) == [{"_id": 2}]
        assert not d.visible.find_one({"_id": 99})

    with login(addr, "writer", DB) as conn:
        expect_denied(conn.admin, {"bulkWrite": 1, "ordered": False,
                                   "ops": [{"insert": 0, "document": {"_id": 100}},
                                           {"insert": 1, "document": {"_id": 101}}],
                                   "nsInfo": [{"ns": f"{DB}.visible"}, {"ns": "outside.hidden"}]})
        assert d.visible.find_one({"_id": 100}) is None
        assert root.outside.hidden.find_one({"_id": 101}) is None
        with conn.start_session() as session:
            opened = conn[DB].command({"find": "visible", "batchSize": 1}, session=session)["cursor"]
            next_batch = {"getMore": opened["id"], "collection": "visible", "batchSize": 1}
            with login(addr, "reader", DB) as second:
                expect_denied(second[DB], next_batch)
            assert len(conn[DB].command(next_batch, session=session)["cursor"]["nextBatch"]) == 1
            d.command({"revokeRolesFromUser": "writer", "roles": ["readWrite"]})
            expect_denied(conn[DB], next_batch)
            expect_denied(conn[DB], {"find": "visible"})
        d.command({"grantRolesToUser": "writer", "roles": ["readWrite"]})
        assert conn[DB].visible.find_one({"_id": 0})


def apply_ops(rows, addr, root):
    """Check cluster permission, per-entry actions and whole-batch admission."""
    name = "restored"
    ns = DB + "." + name
    resource = {"db": DB, "collection": name}
    root[DB].create_collection(name)
    cluster = ["applyOps"]
    for i, (server, actions) in enumerate([
        ([], []), (cluster, []), (cluster + ["appendOplogNote"], []),
        (cluster, ["insert"]), (cluster, ["update"]), (cluster, ["remove"]),
        (cluster, ["insert", "update", "remove"]), (cluster, ["createCollection"]),
    ]):
        role = f"applyRole{i}"
        user = f"applyUser{i}"
        if i:
            grants = [{"resource": {"cluster": True}, "actions": server}]
            if actions:
                grants.append({"resource": resource, "actions": actions})
            root.admin.command({"createRole": role, "roles": [], "privileges": grants})
        grant(root, user, [role] if i else ["root"], "admin")
        add = {"op": "i", "ns": ns, "o": {"_id": i}}
        change = {"op": "u", "ns": ns, "o": {"$set": {"x": 1}}, "o2": {"_id": i}}
        remove = {"op": "d", "ns": ns, "o": {"_id": i}}
        create = {"op": "c", "ns": DB + ".$cmd", "o": {"create": name}}
        note = {"op": "n", "ns": "", "o": {}}
        with login(addr, user) as conn:
            for j, subset in enumerate([[], [note], [add], [change], [remove], [create]]):
                rows[f"apply-{i}-{j}"] = command(conn.admin, {"applyOps": subset}).get("code", 0)
            if i == 3:
                before = {"op": "i", "ns": ns, "o": {"_id": "before"}}
                forbidden = {"op": "d", "ns": DB + ".visible", "o": {"_id": 0}}
                expect_denied(conn.admin, {"applyOps": [before, forbidden]})
                assert root[DB][name].find_one({"_id": "before"}) is None
    root[DB][name].drop()


def map_reduce(rows, addr, root):
    """Resolve all output modes under independent read and destination grants."""
    source, target = "map_input", "map_output"
    other = DB + "_other"
    root[DB][source].insert_one({"n": 1})
    spec = {"map": "function(){emit(1,this.n)}",
            "reduce": "function(k,values){return Array.sum(values)}"}
    for i, actions in enumerate([
        [], ["insert"], ["update"], ["remove"], ["insert", "update"],
        ["insert", "remove"], ["insert", "update", "remove"],
        ["insert", "update", "remove", "bypassDocumentValidation"],
    ]):
        role = f"mapRole{i}"
        privileges = [{"resource": {"db": DB, "collection": source}, "actions": ["find"]}]
        if actions:
            privileges.append({"resource": {"db": DB, "collection": target}, "actions": actions})
        root[DB].command({"createRole": role, "roles": [], "privileges": privileges})
        grant(root, role, [role])
        with login(addr, role, DB) as conn:
            for j, out in enumerate([{"inline": 1}, target, {"replace": target},
                                     {"merge": target}, {"reduce": target}, {"merge": target, "db": other}]):
                for bypass in [False, True]:
                    name = "mapreduce" if j % 2 else "mapReduce"
                    request = {name: source, **spec, "out": out, "bypassDocumentValidation": bypass}
                    rows[f"map-{i}-{j}-{bypass}"] = command(conn[DB], request).get("code", 0)
                    plan = command(conn[DB], {"explain": request, "verbosity": "executionStats"})
                    rows[f"explain-map-{i}-{j}-{bypass}"] = plan.get("code", 0)
                    if "code" not in plan:
                        assert plan["stages"][0]["$cursor"]["executionStats"]["executionSuccess"]
            expect_denied(conn[DB], {"mapReduce": "visible", **spec, "out": {"inline": 1}})
            expect_denied(conn[DB], {"explain": {"mapReduce": "visible", **spec, "out": {"inline": 1}}})
    assert root[other][target].count_documents({}) == 0
    root[DB][source].drop()
    root[DB][target].drop()


def isolation(rows, addr, root):
    with login(addr, "reader", DB) as reader, login(addr, "writer", DB) as writer:
        with reader.start_session() as session:
            # Keep another principal's connection active so $all would
            # expose it if the listener only checked command admission.
            writer[DB].visible.find_one()
            result = reader[DB].command({"find": "visible", "batchSize": 1}, session=session)
            cid = result["cursor"]["id"]
            expect_denied(writer[DB], {"killCursors": "visible", "cursors": [cid]})
            assert reader[DB].command({"getMore": cid, "collection": "visible"}, session=session)["cursor"]["nextBatch"]
            expected = {"user": "reader", "db": DB}
            own = reader.admin.command({"currentOp": 1, "$all": True, "$ownOps": True})["inprog"]
            assert own and all(op.get("effectiveUsers") == [expected] for op in own)
            current = query([{"$currentOp": {"idleConnections": True}}], 1)
            own = reader.admin.command(current)["cursor"]["firstBatch"]
            assert own and all(op.get("effectiveUsers") == [expected] for op in own)
            active = reader.admin.command(query([{"$listLocalSessions": {}}], 1))["cursor"]["firstBatch"]
            name = f"reader@{DB}"
            uid = hashlib.sha256(name.encode()).digest()
            assert active and all(item["user"] == name and item["_id"]["uid"] == uid for item in active)
            assert any(item["_id"]["id"] == session.session_id["id"] for item in active)
            for action in ["endSessions", "killSessions", "refreshSessions"]:
                blocked = command(reader.admin, {action: [{**session.session_id, "uid": Binary(b"X" * 32)}]})
                assert blocked["code"] == 13
                rows[f"session-{action}"] = (blocked["code"], blocked["errmsg"])
            all_sessions = root.admin.command(query([{"$listLocalSessions": {"allUsers": True}}], 1))
            users = {entry.get("user") for entry in all_sessions["cursor"]["firstBatch"]}
            assert {name, f"writer@{DB}"} <= users
            rows["session-users"] = (name, uid)


def catalog_revocation(addr, root):
    # The stored listing was already materialized under the previous grants.
    # Mako conservatively rejects it after partial privilege revocation.
    with login(addr, "narrow", DB) as conn, conn.start_session() as session:
        d = conn[DB]
        spec = {"listCollections": 1, "authorizedCollections": True, "nameOnly": True, "cursor": {"batchSize": 0}}
        opened = d.command(spec, session=session)["cursor"]
        assert opened["id"] and not opened["firstBatch"]
        root[DB].command({"revokePrivilegesFromRole": "narrow", "privileges": [
            {"resource": {**COLL, "collection": "public_view"}, "actions": ["find"]}]})
        try:
            d.command({"getMore": opened["id"], "collection": "$cmd.listCollections"}, session=session)
        except OperationFailure as error:
            assert error.code == 13
        else:
            raise AssertionError("catalog continuation after privilege revocation")
        names = d.command({**spec, "cursor": {}}, session=session)["cursor"]["firstBatch"]
        assert [v["name"] for v in names] == ["visible"]


def node(addr):
    import shutil
    import subprocess

    paths = json.loads((Path(os.environ["CARGO_TARGET_DIR"]) / "mongo-tools/paths.json").read_text())
    with tempfile.TemporaryDirectory(dir=paths["node_project"]) as directory:
        script = Path(directory) / "authorization_driver.mjs"
        shutil.copyfile(Path(__file__).with_name(script.name), script)
        subprocess.run([paths["node"], str(script), addr], check=True, timeout=90)


@contextmanager
def endpoint(binary, data, log, reference, extra=(), ready=wait_ready):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    address = f"127.0.0.1:{port}"
    bind = ["--bind_ip", "127.0.0.1", "--port", str(port), "--nounixsocket"] if reference else ["--bind", address]
    with process([str(binary), "--dbpath", str(data), *bind, "--auth", *extra], stdout=log, stderr=log) as child:
        ready(address, child)
        with open(f"/proc/{child.pid}/exe", "rb") as file:
            digest = hashlib.file_digest(file, "sha256").hexdigest()
        yield address, digest


def observe(binary, reference, log):
    rows = {}
    with tempfile.TemporaryDirectory(prefix="mongo-access-") as temp:
        data = Path(temp) / "data"
        data.mkdir()
        with endpoint(binary, data, log, reference) as (addr, digest):
            with client(addr) as anonymous:
                expect_denied(anonymous[DB], ADMIN)
                anonymous.admin.command(ADMIN)
                for name in ["ping", "buildInfo", "hello", "connectionStatus", "listCommands"]:
                    assert anonymous.admin.command(name)["ok"] == 1
                for spec in [{"find": "c"}, {"insert": "c", "documents": [{"x": 1}]}, {"usersInfo": 1},
                             {"serverStatus": 1}, ADMIN, {"getParameter": "*"}, {"logout": 1}]:
                    expect_denied(anonymous.admin, spec)
                with login(addr) as root:
                    assert root.admin.command("getCmdLineOpts")["parsed"]["security"]["authorization"] == "enabled"
                    matrix(rows, addr, root)
                    user_admin(rows, addr, root)
                    privileges(rows, addr, root)
                    storage_catalog(rows, addr, root)
                    apply_ops(rows, addr, root)
                    map_reduce(rows, addr, root)
                    isolation(rows, addr, root)
                    node(addr)
                    if not reference:
                        catalog_revocation(addr, root)
        with endpoint(binary, data, log, reference) as (addr, second_digest):
            assert digest == second_digest
            with client(addr) as anon:
                expect_denied(anon.admin, ADMIN)
            with login(addr, "reader", DB) as conn:
                assert conn[DB].visible.count_documents({}) == 4
                expect_denied(conn[DB], {"drop": "visible"})
        if not reference:
            empty = Path(temp) / "empty"
            empty.mkdir()
            with endpoint(binary, empty, log, False, ["--setParameter", "enableLocalhostAuthBypass=false"]) as (addr, _):
                with client(addr) as anon:
                    expect_denied(anon.admin, ADMIN)
    return rows, digest


def main():
    if not Path("/.dockerenv").exists() and not Path("/run/.containerenv").exists():
        raise RuntimeError("authorization tests require a container")
    target = Path(os.environ["CARGO_TARGET_DIR"])
    paths = json.loads((target / "mongo-tools/paths.json").read_text())
    results = target / "mongodb-access"
    results.mkdir(exist_ok=True)
    with (results / "mongo.log").open("w") as log:
        expected, _ = observe(paths["mongod"], True, log)
    with (results / "mako.log").open("w") as log:
        actual, digest = observe(target / "debug/mako-mongodb", False, log)
    diff = [(k, actual.get(k), expected.get(k)) for k in actual.keys() | expected.keys() if actual.get(k) != expected.get(k)]
    assert not diff, sorted(diff)[:20]
    print(json.dumps({"binary_sha256": digest, "command_checks": len(expected), "durable_restart": True}))


if __name__ == "__main__":
    main()
