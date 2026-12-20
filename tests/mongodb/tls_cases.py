"""Disposable TLS and X.509 interoperability checks. No test keys leave the temporary directory."""
import json
import os
from pathlib import Path
import shutil
import socket
import ssl
import subprocess
import tempfile
import time

from pymongo import MongoClient
from pymongo.errors import OperationFailure, PyMongoError

from integration import client
from authorization_cases import ADMIN, DB, PWD, READ, command, endpoint, expect_denied, grant

SUBJECT = "CN=Example Reader,OU=Clients,O=Example Applications"


def openssl(directory, *args):
    return subprocess.run(["openssl", *args], cwd=directory, check=True,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=20).stdout


def certificates(base):
    """Use certificates with separate client/server usages and explicit SANs."""
    openssl(base, "req", "-newkey", "rsa:2048", "-nodes", "-x509", "-days", "3",
            "-subj", "/CN=Mako test CA", "-keyout", "ca.key", "-out", "ca.crt",
            "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign,cRLSign")
    for name in ["server", "renewal", "reader", "other"]:
        is_client = name in {"reader", "other"}
        common = "Example Reader" if name == "reader" else "Other Client"
        subject = (f"/O=Example Applications/OU=Clients/CN={common}" if is_client
                   else "/O=Example Servers/OU=Database/CN=localhost")
        openssl(base, "req", "-newkey", "rsa:2048", "-nodes", "-subj", subject,
                "-keyout", f"{name}.key", "-out", f"{name}.csr")
        ext = "basicConstraints=CA:FALSE\nkeyUsage=critical,digitalSignature,keyEncipherment\n"
        ext += ("extendedKeyUsage=clientAuth\n" if is_client else
                "extendedKeyUsage=serverAuth\nsubjectAltName=DNS:localhost,IP:127.0.0.1\n")
        (base / "ext").write_text(ext)
        openssl(base, "x509", "-req", "-in", f"{name}.csr", "-CA", "ca.crt", "-CAkey", "ca.key",
                "-CAcreateserial", "-days", "2", "-extfile", "ext", "-out", f"{name}.crt")
        bundle = (base / f"{name}.pem")
        bundle.write_bytes((base / f"{name}.crt").read_bytes() + (base / f"{name}.key").read_bytes())
        bundle.chmod(0o600)
    assert openssl(base, "x509", "-in", "reader.crt", "-noout", "-subject", "-nameopt",
                   "RFC2253").decode().strip() == "subject=" + SUBJECT


def connect(addr, base, identity=None, **kwargs):
    if identity:
        kwargs["tlsCertificateKeyFile"] = str(kwargs.pop("identity_dir", base) / f"{identity}.pem")
    return MongoClient(addr, tls=True, tlsCAFile=str(base / "ca.crt"), directConnection=True,
                       serverSelectionTimeoutMS=kwargs.pop("serverSelectionTimeoutMS", 5000), socketTimeoutMS=5000, retryWrites=False,
                       maxPoolSize=1, **kwargs)


def flags(base, mode="requireTLS", ca=True, optional=False):
    args = ["--tlsMode", mode, "--tlsCertificateKeyFile", str(base / "server.pem")]
    if ca:
        args.extend(["--tlsCAFile", str(base / "ca.crt")])
    if optional:
        args.append("--tlsAllowConnectionsWithoutCertificates")
    return args

def ready(addr, child):
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        if child.poll() is not None:
            raise RuntimeError(f"TLS server exited with status {child.returncode}")
        try:
            host, port = addr.split(":")
            with socket.create_connection((host, int(port)), timeout=1):
                return
        except OSError:
            time.sleep(.05)
    raise RuntimeError("TLS server did not listen")


def rejected(connection):
    with connection:
        try:
            connection.admin.command("ping")
        except OperationFailure:
            raise  # an application-level error means the transport was accepted
        except PyMongoError:
            return
        raise AssertionError("server accepted an invalid transport")


def x509(addr, base, identity="reader", **options):
    return connect(addr, base, identity, authMechanism="MONGODB-X509", authSource="$external", **options)


def status(conn):
    return conn.admin.command("connectionStatus")["authInfo"]


def auth(rows, addr, base):
    mechanism = {"authenticate": 1, "mechanism": "MONGODB-X509"}
    user = {"user": SUBJECT, "db": "$external"}
    for opts in [{}, {"username": SUBJECT}]:
        with x509(addr, base, **opts) as conn:
            assert status(conn) == {"authenticatedUsers": [user], "authenticatedUserRoles": [READ]}
            assert conn[DB].visible.find_one() == {"_id": 1}
            expect_denied(conn[DB], {"insert": "visible", "documents": [{"_id": 2}]})
            expect_denied(conn.admin, {"rotateCertificates": 1})
            conn["$external"].command("logout")
            assert status(conn)["authenticatedUsers"] == []
            expect_denied(conn[DB], {"find": "visible"})
    for identity, code in [("other", 11), (None, 18)]:
        try:
            with x509(addr, base, identity) as conn:
                conn.admin.command("ping")
        except OperationFailure as exc:
            assert exc.code == code, exc
        else:
            raise AssertionError("certificate authentication succeeded without an account")
    for index, (source, name, code) in enumerate([
        ("$external", None, None), ("$external", SUBJECT, None), ("$external", "", None),
        ("$external", "wrong", 18), ("admin", None, 17),
    ]):
        with connect(addr, base, "reader") as conn:
            opts = {} if name is None else {"user": name}
            result = command(conn[source], {**mechanism, **opts})
            assert result.get("code") == code, result
            rows[f"explicit-{index}"] = result
            assert status(conn)["authenticatedUsers"] == ([user] if code is None else [])
    for index, (options, valid) in enumerate([
        ({"db": "$external"}, True), ({}, True), ({"db": "admin"}, False),
        ({"user": "wrong", "db": "$external"}, False),
    ]):
        with connect(addr, base, "reader") as conn:
            spec = {**mechanism, **options}
            response = conn.admin.command({"hello": 1, "speculativeAuthenticate": spec})
            assert ("speculativeAuthenticate" in response) == valid, response
            rows[f"speculative-{index}"] = response.get("speculativeAuthenticate", {})
            assert status(conn)["authenticatedUsers"] == ([user] if valid else [])
    with connect(addr, base) as conn:
        response = conn.admin.command({"hello": 1, "saslSupportedMechs": "$external." + SUBJECT})
        assert response["saslSupportedMechs"] == []
        result = command(conn["$external"], {**mechanism, "user": SUBJECT})
        assert result["code"] == 18
        rows["missing-cert"] = result
    for method in ["SCRAM-SHA-1", "SCRAM-SHA-256"]:
        with connect(addr, base, username="reader", password=PWD, authSource=DB,
                     authMechanism=method, compressors="zlib") as conn:
            assert conn[DB].visible.find_one() == {"_id": 1}
            expect_denied(conn[DB], {"drop": "visible"})


def node(addr, base):
    paths = json.loads((Path(os.environ["CARGO_TARGET_DIR"]) / "mongo-tools/paths.json").read_text())
    with tempfile.TemporaryDirectory(dir=paths["node_project"]) as directory:
        script = Path(directory) / "tls_driver.mjs"
        shutil.copyfile(Path(__file__).with_name(script.name), script)
        subprocess.run([paths["node"], str(script), addr, str(base), SUBJECT], check=True, timeout=60)

def read_leaf(addr, base):
    context = ssl.create_default_context(cafile=str(base / "ca.crt"))
    context.load_cert_chain(str(base / "reader.pem"))
    host, port = addr.split(":")
    with socket.create_connection((host, int(port)), timeout=5) as raw:
        with context.wrap_socket(raw, server_hostname=host) as connection:
            return connection.getpeercert(binary_form=True)


def rotation(rows, addr, base, admin):
    pem = base / "server.pem"
    original = pem.read_bytes()
    renewed = (base / "renewal.pem").read_bytes()
    old_id = admin.command("hello")["connectionId"]
    before = read_leaf(addr, base)
    assert before == ssl.PEM_cert_to_DER_cert((base / "server.crt").read_text())
    section = admin.command("serverStatus")["security"]
    assert section["SSLServerSubjectName"] == "CN=localhost,OU=Database,O=Example Servers", section
    expiry = openssl(base, "x509", "-in", "server.crt", "-noout", "-enddate").decode().strip()
    assert section["SSLServerCertificateExpirationDate"].strftime("%b %e %T %Y GMT") == expiry.split("=")[1]
    try:
        ca = base / "ca.crt"
        valid = ca.read_bytes()
        try:
            ca.write_bytes(b"invalid")
            failure = command(admin, {"rotateCertificates": 1})
            assert failure["code"] == 140, failure
            rows["invalid-ca"] = [failure["code"], failure["codeName"]]
        finally:
            ca.write_bytes(valid)
        assert read_leaf(addr, base) == before
        pem.unlink()
        failure = command(admin, {"rotateCertificates": 1})
        assert failure["code"] == 140, failure
        rows["missing-key"] = failure
        assert read_leaf(addr, base) == before
        pem.write_bytes((base / "renewal.crt").read_bytes() + (base / "server.key").read_bytes())
        pem.chmod(0o600)
        failure = command(admin, {"rotateCertificates": 1})
        assert failure["code"] == 140, failure
        rows["wrong-key"] = [failure["code"], failure["codeName"]]
        assert read_leaf(addr, base) == before
        pem.write_bytes(renewed)
        rows["rotated"] = admin.command({"rotateCertificates": 1, "message": "scheduled test"})
        assert admin.command("hello")["connectionId"] == old_id
        assert read_leaf(addr, base) == ssl.PEM_cert_to_DER_cert((base / "renewal.crt").read_text())
        with x509(addr, base) as conn:
            assert conn[DB].visible.count_documents({}) == 1
    finally:
        pem.write_bytes(original)
        pem.chmod(0o600)


def promotion(rows, addr, base):
    with client(addr, maxPoolSize=1) as plain, connect(
        addr, base, username="bootstrap", password=PWD, authSource="admin"
    ) as root:
        old_id = plain.admin.command("hello")["connectionId"]
        result = command(plain["$external"], {"authenticate": 1, "mechanism": "MONGODB-X509", "user": SUBJECT})
        assert result["code"] == 18
        params = {"getParameter": 1, "tlsMode": 1, "sslMode": 1, "allowDiskUseByDefault": 1}
        rows["before"] = root.admin.command(params)
        for i, change in enumerate([
            {"tlsMode": "disabled"},
            {"tlsMode": "requireTLS", "allowDiskUseByDefault": False},
            {"allowDiskUseByDefault": True, "tlsMode": "preferTLS"},
            {"sslMode": "allowSSL"},
            {"sslMode": "requireSSL"},
            {"tlsMode": "preferTLS"},
        ]):
            rows[f"change-{i}"] = command(root.admin, {"setParameter": 1, **change})
            after = root.admin.command(params)
            rows[f"modes-{i}"] = after
            if after["tlsMode"] == "preferTLS":
                with client(addr) as fresh:
                    fresh.admin.command("ping")
        assert after["tlsMode"] == "requireTLS" and after["sslMode"] == "requireSSL"
        assert plain.admin.command("hello")["connectionId"] == old_id
        rejected(client(addr, serverSelectionTimeoutMS=650))
        with x509(addr, base) as conn:
            assert conn[DB].visible.find_one() == {"_id": 1}


def revoke(base, identity):
    config = base / "ca.conf"
    config.write_text("""[ca]
default_ca = test
[test]
database = index
certificate = ca.crt
private_key = ca.key
default_md = sha256
default_crl_days = 2
crlnumber = crlnumber
""")
    if not (base / "index").exists():
        (base / "index").touch()
        (base / "crlnumber").write_text("01\n")
    openssl(base, "ca", "-batch", "-config", str(config), "-revoke", f"{identity}.crt")
    openssl(base, "ca", "-batch", "-config", str(config), "-gencrl", "-out", "revoked.pem")

def protocol(addr, base, version, allowed):
    context = ssl.create_default_context(cafile=str(base / "ca.crt"))
    context.minimum_version = context.maximum_version = version
    context.load_cert_chain(str(base / "reader.pem"))
    host, port = addr.split(":")
    with socket.create_connection((host, int(port)), timeout=5) as raw:
        try:
            with context.wrap_socket(raw, server_hostname=host):
                assert allowed, f"unexpected protocol accepted: {version}"
        except (ssl.SSLError, ConnectionResetError):
            if allowed:
                raise


def revocation(rows, binary, data, log, reference, base, digest):
    for file in ("index", "crlnumber"):
        (base / file).unlink(missing_ok=True)
    revoke(base, "other")
    args = ["--sslMode", "requireSSL", "--sslPEMKeyFile", str(base / "server.pem"),
            "--sslCAFile", str(base / "ca.crt"), "--sslCRLFile", str(base / "revoked.pem"),
            "--sslDisabledProtocols", "TLS1_3"]
    with endpoint(binary, data, log, reference, args, ready) as (addr, fourth):
        assert fourth == digest
        protocol(addr, base, ssl.TLSVersion.TLSv1_2, True)
        protocol(addr, base, ssl.TLSVersion.TLSv1_3, False)
        with connect(addr, base, "reader", username="bootstrap", password=PWD, authSource="admin") as root:
            rows["revocation-options"] = root.admin.command("getCmdLineOpts")["parsed"]["net"]["tls"]
            rejected(connect(addr, base, "other", serverSelectionTimeoutMS=650))
            old = root.admin.command("hello")["connectionId"]
            revoke(base, "reader")
            with x509(addr, base) as fresh:
                assert fresh[DB].visible.find_one() == {"_id": 1}
            rows["revoked"] = root.admin.command("rotateCertificates")
            rejected(connect(addr, base, "reader", serverSelectionTimeoutMS=650))
            assert root.admin.command("hello")["connectionId"] == old


def observe(binary, reference, log, base, rogue):
    rows = {}
    with tempfile.TemporaryDirectory(prefix="mongo-tls-data-") as temp:
        data = Path(temp)
        args = flags(base, optional=True)
        with endpoint(binary, data, log, reference, args, ready) as (addr, digest):
            with connect(addr, base) as anon:
                anon.admin.command(ADMIN)
            with connect(addr, base, username="bootstrap", password=PWD, authSource="admin") as root:
                rows["configuration"] = root.admin.command("getCmdLineOpts")["parsed"]["net"]["tls"]
                root["$external"].command({"createUser": SUBJECT, "roles": [READ]})
                grant(root, "reader", ["read"])
                root[DB].visible.insert_one({"_id": 1})
                rejected(client(addr, serverSelectionTimeoutMS=650))
                rejected(connect(addr, rogue, serverSelectionTimeoutMS=650))
                rejected(connect(addr, base, "reader", identity_dir=rogue, serverSelectionTimeoutMS=650))
                auth(rows, addr, base)
                node(addr, base)
                rotation(rows, addr, base, root.admin)
        with endpoint(binary, data, log, reference, [*flags(base), "--tlsDisabledProtocols", "TLS1_2"], ready) as (addr, second):
            assert second == digest
            protocol(addr, base, ssl.TLSVersion.TLSv1_2, False)
            protocol(addr, base, ssl.TLSVersion.TLSv1_3, True)
            with x509(addr, base) as conn:
                assert conn[DB].visible.count_documents({}) == 1
            rejected(connect(addr, base, serverSelectionTimeoutMS=650))
            rejected(client(addr, serverSelectionTimeoutMS=650))
        args = flags(base, "allowTLS", optional=True)
        with endpoint(binary, data, log, reference, args, ready) as (addr, third):
            assert third == digest
            promotion(rows, addr, base)
        revocation(rows, binary, data, log, reference, base, digest)
        args = [*flags(base), "--setParameter", "authenticationMechanisms=SCRAM-SHA-256"]
        with endpoint(binary, data, log, reference, args, ready) as (addr, last):
            assert digest == last
            with connect(addr, base, "reader") as conn:
                request = {"authenticate": 1, "mechanism": "MONGODB-X509"}
                hello = conn.admin.command({"hello": 1, "speculativeAuthenticate": request})
                assert "speculativeAuthenticate" not in hello
                result = command(conn["$external"], request)
                assert result["code"] == 18 and status(conn)["authenticatedUsers"] == []
                rows["disabled-x509"] = result
            with connect(addr, base, "reader", username="reader", password=PWD, authSource=DB) as conn:
                assert conn[DB].visible.count_documents({}) == 1
    return rows, digest


def routed_tls(binary, reference, base, log):
    """Two listeners can change modes and rotate their certificates independently."""
    from contextlib import ExitStack
    from integration import process
    from replica_group import addresses, poll

    with tempfile.TemporaryDirectory(prefix="router-tls-") as temp, ExitStack() as stack:
        member, router = addresses(2)
        settings = flags(base, "allowTLS", optional=True)

        def start(executable, bind, *args):
            common = (["--bind_ip", "127.0.0.1", "--port", bind.split(":")[1], "--nounixsocket"]
                      if reference else ["--bind", bind])
            child = stack.enter_context(process([str(executable), *common, *args, *settings], stdout=log, stderr=log))
            ready(bind, child)
            return child

        extra = (["--configsvr", "--wiredTigerCacheSizeGB", "0.25", "--oplogSize", "60"]
                 if reference else ["--makoRouter", router])
        child = start(binary, member, "--replSet", "cfg", "--dbpath", temp, *extra)
        direct = stack.enter_context(connect(member, base))
        direct.admin.command({"replSetInitiate": {"_id": "cfg", "configsvr": True,
                                                  "members": [{"_id": 0, "host": member}]}})
        poll(lambda: direct.admin.command("hello").get("isWritablePrimary"))
        if reference:
            start(Path(binary).with_name("mongos"), router, "--configdb", "cfg/" + member)
        else:
            ready(router, child)
        routed = stack.enter_context(connect(router, base))
        assert routed.admin.command("hello")["msg"] == "isdbgrid"
        results = []

        def modes():
            result = [c.admin.command({"getParameter": 1, "tlsMode": 1})["tlsMode"] for c in (direct, routed)]
            results.append(result)
            return result

        assert modes() == ["allowTLS", "allowTLS"]
        for new in ("preferTLS", "requireTLS"):
            routed.admin.command({"setParameter": 1, "tlsMode": new})
            assert modes() == ["allowTLS", new]
        rejected(client(router, serverSelectionTimeoutMS=650))
        with client(member) as plain:
            plain.admin.command("ping")
        old = read_leaf(router, base)
        assert read_leaf(member, base) == old
        path = base / "server.pem"
        original = path.read_bytes()
        try:
            path.write_bytes((base / "renewal.pem").read_bytes())
            routed.admin.command({"rotateCertificates": 1})
            new = read_leaf(router, base)
            assert new != old and read_leaf(member, base) == old
            results.append("router")
            direct.admin.command({"rotateCertificates": 1})
            assert new == read_leaf(member, base)
            results.append("member")
        finally:
            path.write_bytes(original)
        return results


def main():
    if not Path("/.dockerenv").exists() and not Path("/run/.containerenv").exists():
        raise RuntimeError("TLS tests require a container")
    target = Path(os.environ["CARGO_TARGET_DIR"])
    paths = json.loads((target / "mongo-tools/paths.json").read_text())
    results = target / "mongodb-tls"
    results.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="mongo-tls-") as temp:
        base = Path(temp)
        rogue = base / "rogue"
        rogue.mkdir()
        certificates(base)
        certificates(rogue)
        with (results / "mongo.log").open("w") as log:
            expected, _ = observe(paths["mongod"], True, log, base, rogue)
            expected["router"] = routed_tls(paths["mongod"], True, base, log)
        with (results / "mako.log").open("w") as log:
            actual, digest = observe(target / "debug/mako-mongodb", False, log, base, rogue)
            actual["router"] = routed_tls(target / "debug/mako-mongodb", False, base, log)
    diff = [(k, actual.get(k), expected.get(k)) for k in actual.keys() | expected.keys() if actual.get(k) != expected.get(k)]
    assert not diff, sorted(diff)[:10]
    print(json.dumps({"binary_sha256": digest, "tls_comparisons": len(expected), "x509": True,
                      "rotation": True, "router": True, "durable_restart": True}))


if __name__ == "__main__":
    main()
