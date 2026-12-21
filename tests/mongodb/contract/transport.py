"""Private, short-lived TLS material for a single loopback deployment."""

from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import tempfile


def issue(directory, *, replacement=False):
    directory = Path(directory)
    directory.mkdir(mode=0o700)
    ca = directory / "ca.pem"
    server = directory / "server.pem"
    with tempfile.TemporaryDirectory(dir=directory) as build:
        root = Path(build)

        def openssl(*args):
            subprocess.run(["openssl", *args], cwd=root, check=True, capture_output=True, timeout=20)

        def request(name, *opts):
            openssl("req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
                    "-noenc", "-keyout", f"{name}.key", "-subj", f"/O=Contract/CN={name}", *opts)

        request("authority", "-x509", "-days", "1", "-addext", "basicConstraints=critical,CA:TRUE",
                "-addext", "keyUsage=critical,keyCertSign,cRLSign", "-out", ca)
        (root / "extensions").write_text(
            "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\n"
            "extendedKeyUsage=serverAuth,clientAuth\nsubjectAltName=DNS:localhost,IP:127.0.0.1\n")
        for serial, stem in enumerate(("server", "next") if replacement else ("server",), 2):
            request("localhost", "-out", "server.csr")
            openssl("x509", "-req", "-in", "server.csr", "-CA", ca, "-CAkey", "authority.key",
                    "-set_serial", str(serial), "-days", "1", "-extfile", "extensions", "-out", "cert.pem")
            bundle = directory / (stem + ".pem")
            bundle.touch(mode=0o600, exist_ok=False)
            bundle.write_bytes((root / "cert.pem").read_bytes() + (root / "localhost.key").read_bytes())
            if replacement:
                openssl("x509", "-in", "cert.pem", "-outform", "DER", "-out", directory / (stem + ".der"))
    return ca, server


def arguments(data, *, member_key=False, replacement=False):
    if member_key and replacement:
        raise ValueError("certificate file tests require an isolated standalone")
    ca, server = issue(data / "transport", replacement=replacement)
    args = ["--noauth" if replacement else "--auth",
            "--tlsMode", "requireTLS", "--tlsCAFile", ca, "--tlsCertificateKeyFile", server,
            "--tlsAllowConnectionsWithoutCertificates"]
    if member_key:
        key = ca.parent / "member.key"
        key.touch(mode=0o600, exist_ok=False)
        key.write_text(secrets.token_hex(48))
        args.extend(["--keyFile", key])
    return args


def connect(port, ca):
    context = ssl.create_default_context(cafile=ca)
    address = "127.0.0.1"
    raw = socket.create_connection((address, port), timeout=10)
    try:
        return context.wrap_socket(raw, server_hostname=address)
    except BaseException:
        raw.close()
        raise
