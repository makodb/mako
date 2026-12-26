"""Private, short-lived TLS material for a single loopback deployment."""

from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import tempfile


def issue(directory, *, replacement=False, client=False, dns_fixture=False, kmip=False):
    directory = Path(directory)
    directory.mkdir(mode=0o700)
    ca = directory / "ca.pem"
    server = directory / "server.pem"
    with tempfile.TemporaryDirectory(dir=directory) as build:
        root = Path(build)

        def openssl(*args):
            subprocess.run(["openssl", *args], cwd=root, check=True, capture_output=True, timeout=20)

        def request(name, *opts, org="Contract"):
            openssl("req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
                    "-noenc", "-keyout", f"{name}.key", "-subj", f"/O={org}/CN={name}", *opts)

        request("authority", "-x509", "-days", "1", "-addext", "basicConstraints=critical,CA:TRUE",
                "-addext", "keyUsage=critical,keyCertSign,cRLSign", "-out", ca)
        (root / "extensions").write_text(
            "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\n"
            "extendedKeyUsage=serverAuth,clientAuth\nsubjectAltName="
            + ("DNS:kmip.example.test" if kmip else "DNS:localhost,IP:127.0.0.1")
            + (",DNS:localhost.test.build.10gen.cc,DNS:localhost.sub.test.build.10gen.cc" if dns_fixture else "")
            + "\n")
        def sign(name, stem, serial):
            openssl("x509", "-req", "-in", "leaf.csr", "-CA", ca, "-CAkey", "authority.key",
                    "-set_serial", str(serial), "-days", "1", "-extfile", "extensions", "-out", "cert.pem")
            bundle = directory / (stem + ".pem")
            bundle.touch(mode=0o600, exist_ok=False)
            bundle.write_bytes((root / "cert.pem").read_bytes() + (root / (name + ".key")).read_bytes())

        for serial, stem in enumerate(("server", "next") if replacement else ("server",), 2):
            request("localhost", "-out", "leaf.csr")
            sign("localhost", stem, serial)
            if replacement:
                openssl("x509", "-in", "cert.pem", "-outform", "DER", "-out", directory / (stem + ".der"))
        if client:
            (root / "extensions").write_text(
                "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\n"
                "extendedKeyUsage=clientAuth\n")
            request("reader", "-out", "leaf.csr", org="ContractClients")
            sign("reader", "client", 4)
    return ca, server


def arguments(data, *, member_key=False, replacement=False, client=False):
    if member_key and replacement:
        raise ValueError("certificate file tests require an isolated standalone")
    ca, server = issue(data / "transport", replacement=replacement, client=client)
    if client:
        # Start the TLS setter cases with unrelated trust in the URI.
        issue(ca.parent / "other")
    args = ["--noauth" if replacement else "--auth",
            "--tlsMode", "requireTLS", "--tlsCAFile", ca, "--tlsCertificateKeyFile", server,
            "--tlsAllowConnectionsWithoutCertificates"]
    if member_key:
        key = ca.parent / "member.key"
        key.touch(mode=0o600, exist_ok=False)
        key.write_text(secrets.token_hex(48))
        args.extend(["--keyFile", key])
    return args


def connect(port, ca, *, client=False):
    context = ssl.create_default_context(cafile=ca)
    if client:
        context.load_cert_chain(Path(ca).with_name("client.pem"))
    address = "127.0.0.1"
    raw = socket.create_connection((address, port), timeout=10)
    try:
        return context.wrap_socket(raw, server_hostname=address)
    except BaseException:
        raw.close()
        raise
