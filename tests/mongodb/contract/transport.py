"""Private, short-lived TLS material for a single loopback deployment."""

from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import tempfile


def issue(directory):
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
        request("localhost", "-out", "server.csr")
        (root / "extensions").write_text(
            "basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature\n"
            "extendedKeyUsage=serverAuth,clientAuth\nsubjectAltName=DNS:localhost,IP:127.0.0.1\n")
        openssl("x509", "-req", "-in", "server.csr", "-CA", ca, "-CAkey", "authority.key",
                "-set_serial", "2", "-days", "1", "-extfile", "extensions", "-out", "cert.pem")
        server.touch(mode=0o600)
        server.write_bytes((root / "cert.pem").read_bytes() + (root / "localhost.key").read_bytes())
    return ca, server


def arguments(data, *, member_key=False):
    ca, server = issue(data / "transport")
    args = ["--auth", "--tlsMode", "requireTLS", "--tlsCAFile", ca, "--tlsCertificateKeyFile", server,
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
