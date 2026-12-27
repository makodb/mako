"""Client authentication and authorization on a fixed group of voters."""
from contextlib import ExitStack
import json
import secrets
import subprocess

import replica_output

from pymongo import MongoClient, ReadPreference
from pymongo.errors import OperationFailure
from pymongo.write_concern import WriteConcern

from integration import client
from retry_writes import send


def run(group, set_name, script):
    leader = group.primary()
    address = group.hosts[leader]
    password = secrets.token_urlsafe(24)
    key = secrets.token_urlsafe(24)
    wc = {"w": 3, "wtimeout": 20000}
    checks = []

    def credentials(user="manager"):
        return {"username": user, "password": password if user == "manager" else key,
                "authSource": "admin", "authMechanism": "SCRAM-SHA-256"}

    def denied(call):
        try:
            call()
        except OperationFailure as error:
            assert error.code == 13, error.code
            checks.append((error.code, error.details["codeName"]))
        else:
            raise AssertionError("operation should require more privileges")

    def restricted():
        for host in group.hosts:
            for command in [{"replSetGetStatus": 1, "$db": "admin"},
                            {"find": "rows", "$db": "secure", "$readPreference": {"mode": "secondaryPreferred"}}]:
                result = send(host, command)
                assert result.get("code") == 13, result
                checks.append(result["code"])

    # The localhost exception permits the first administrator. All later
    # requests require the privileges stored in the replicated catalog.
    initial = send(address, {"createUser": "manager", "pwd": password, "roles": ["root"],
                             "writeConcern": wc, "$db": "admin"})
    assert initial["ok"] and not initial.get("writeConcernError"), initial.get("code")
    restricted()
    with ExitStack() as stack:
        def connect(user="manager"):
            return stack.enter_context(MongoClient(
                ",".join(group.hosts), replicaSet=set_name, heartbeatFrequencyMS=500, maxPoolSize=1,
                serverSelectionTimeoutMS=35000, socketTimeoutMS=30000, **credentials(user)))

        admin = connect()
        table = admin.secure.get_collection("rows", write_concern=WriteConcern(w=3, wtimeout=20000))
        assert table.insert_one({"_id": 1, "n": 1}).acknowledged
        role = {"role": "observer", "db": "secure"}
        admin.secure.command({"createRole": "observer", "roles": [], "privileges": [
            {"resource": {"db": "secure", "collection": "rows"}, "actions": ["find"]}],
            "writeConcern": wc})
        admin.admin.command({"createUser": "reader", "pwd": key, "roles": [role], "writeConcern": wc})

        def check_reader(conn, n):
            active = conn.admin.command("connectionStatus")["authInfo"]["authenticatedUsers"]
            assert active == [{"user": "reader", "db": "admin"}], active
            checks.append(active)
            rows = conn.secure.get_collection("rows", read_preference=ReadPreference.SECONDARY_PREFERRED)
            doc = rows.find_one({"_id": 1})
            assert doc == {"_id": 1, "n": n}, doc
            checks.append(doc)
            denied(lambda: conn.admin.command("replSetGetStatus"))
            denied(lambda: conn.local.get_collection(
                "oplog.rs", read_preference=ReadPreference.SECONDARY_PREFERRED).find_one())

        for i, host in enumerate(group.hosts):
            with client(host, **credentials()) as owner:
                status = owner.admin.command("replSetGetStatus")
                assert status["myState"] == (1 if i == leader else 2)
            with client(host, **credentials("reader")) as reader:
                check_reader(reader, 1)
        # Authorization happens on the member that reads the source.
        # Exercise positive and negative checks over one authenticated
        # connection as the primary updates its replicated privileges.
        secondary = group.hosts[(leader + 1) % len(group.hosts)]
        with client(secondary, **credentials("reader")) as reader:
            def publish(mode, target="sink", **options):
                return reader.secure.command(
                    {**replica_output.output(mode, target), **options, "writeConcern": wc},
                    read_preference=ReadPreference.SECONDARY)

            for mode in replica_output.MODES:
                denied(lambda: publish(mode))
            grant = {"resource": {"db": "secure", "collection": "sink"},
                     "actions": ["insert", "update", "remove"]}
            admin.secure.command({"grantPrivilegesToRole": "observer", "privileges": [grant],
                                  "writeConcern": wc})
            for mode in replica_output.MODES:
                denied(lambda: publish(mode, "other"))
                denied(lambda: publish(mode, bypassDocumentValidation=True))
                reply = publish(mode)
                assert reply["ok"] and not reply.get("writeConcernError"), reply
                checks.append((replica_output.result(reply), admin.secure.sink.find_one()))
            admin.secure.command({"revokePrivilegesFromRole": "observer", "privileges": [grant],
                                  "writeConcern": wc})
            denied(lambda: publish("$out"))
            denied(lambda: publish("$merge"))
            assert admin.secure.other.find_one() is None
        observer = connect("reader")
        denied(lambda: observer.secure.rows.insert_one({"_id": 2}))
        admin.admin.command({"revokeRolesFromUser": "reader", "roles": [role], "writeConcern": wc})
        denied(lambda: observer.secure.rows.find_one())
        admin.admin.command({"grantRolesToUser": "reader", "roles": [role], "writeConcern": wc})
        check_reader(observer, 1)
        group.kill(leader)
        elected = group.primary()
        assert elected != leader
        assert admin.secure.rows.update_one({"_id": 1}, {"$inc": {"n": 1}}).modified_count == 1
        assert observer.secure.rows.find_one() == {"_id": 1, "n": 2}
        denied(lambda: observer.secure.rows.delete_one({"_id": 1}))
        group.start(leader)
        group.ready(leader)
        group.primary()
        table.insert_one({"_id": 3})
        restricted()
        with client(address, **credentials("reader")) as restored:
            check_reader(restored, 2)
        args = [group.paths["node"], str(script), group.hosts[leader], set_name]
        result = subprocess.run(args, input=key, capture_output=True, text=True, timeout=45)
        assert result.returncode == 0, result.stderr
        checks.append(json.loads(result.stdout))
        admin.secure.command({"dropRole": "observer", "writeConcern": wc})
        denied(lambda: observer.secure.rows.find_one())
        admin.admin.command({"dropUser": "reader", "writeConcern": wc})
    return checks
