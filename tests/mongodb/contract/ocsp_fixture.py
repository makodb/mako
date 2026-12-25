"""Ephemeral loopback issuer, responder and status probe for the driver test plan."""

from contextlib import contextmanager
from datetime import datetime, timedelta, timezone
import base64
from http.server import BaseHTTPRequestHandler, HTTPServer
from ipaddress import ip_address
import subprocess
from threading import Thread
from urllib.parse import unquote

from mongo80.terms import Violation


def private_key(algorithm):
    from cryptography.hazmat.primitives.asymmetric import ec, rsa
    if algorithm == "rsa":
        return rsa.generate_private_key(public_exponent=65537, key_size=2048)
    if algorithm == "ecdsa":
        return ec.generate_private_key(ec.SECP256R1())
    raise ValueError("unexpected certificate algorithm")


def issue(root, fixture, port):
    """Create one isolated trust root. Neither authority nor responder keys are written."""
    from cryptography import x509
    from cryptography.hazmat.primitives import hashes, serialization as pem
    from cryptography.x509 import ocsp
    from cryptography.x509.oid import AuthorityInformationAccessOID, ExtendedKeyUsageOID, NameOID

    root.mkdir(mode=0o700)
    now = datetime.now(timezone.utc)
    algorithm = fixture["algorithm"]
    ca_key = private_key(algorithm)
    ca_name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "Private OCSP issuer")])

    def builder(subject, key, ca=False):
        return (x509.CertificateBuilder().subject_name(subject).issuer_name(ca_name).public_key(key.public_key())
                .serial_number(x509.random_serial_number()).not_valid_before(now - timedelta(hours=1))
                .not_valid_after(now + timedelta(days=1))
                .add_extension(x509.BasicConstraints(ca=ca, path_length=None), critical=True)
                .add_extension(x509.KeyUsage(digital_signature=True, key_cert_sign=ca, crl_sign=ca,
                                            key_encipherment=not ca and algorithm == "rsa",
                                            content_commitment=False, data_encipherment=False,
                                            key_agreement=False, encipher_only=False, decipher_only=False), critical=True)
                .add_extension(x509.SubjectKeyIdentifier.from_public_key(key.public_key()), critical=False)
                .add_extension(x509.AuthorityKeyIdentifier.from_issuer_public_key(ca_key.public_key()), critical=False))

    issuer = builder(ca_name, ca_key, True).sign(ca_key, hashes.SHA256())
    server_key = private_key(algorithm)
    address = x509.UniformResourceIdentifier(f"http://127.0.0.1:{port}/status")
    access = x509.AccessDescription(AuthorityInformationAccessOID.OCSP, address)
    name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "localhost")])
    leaf = (builder(name, server_key)
            .add_extension(x509.SubjectAlternativeName([x509.DNSName("localhost"),
                                                        x509.IPAddress(ip_address("127.0.0.1"))]), critical=False)
            .add_extension(x509.ExtendedKeyUsage([ExtendedKeyUsageOID.SERVER_AUTH, ExtendedKeyUsageOID.CLIENT_AUTH]),
                           critical=False)
            .add_extension(x509.AuthorityInformationAccess([access]), critical=False))
    if fixture["mustStaple"]:
        leaf = leaf.add_extension(x509.TLSFeature([x509.TLSFeatureType.status_request]), critical=False)
    server = leaf.sign(ca_key, hashes.SHA256())
    (root / "ca.pem").write_bytes(issuer.public_bytes(pem.Encoding.PEM))
    (root / "leaf.pem").write_bytes(server.public_bytes(pem.Encoding.PEM))
    bundle = root / "server.pem"
    bundle.touch(mode=0o600, exist_ok=False)
    bundle.write_bytes(server.public_bytes(pem.Encoding.PEM) + server_key.private_bytes(
        pem.Encoding.PEM, pem.PrivateFormat.PKCS8, pem.NoEncryption()))
    if fixture["status"] == "unavailable":
        return server.serial_number, None

    signer, key = issuer, ca_key
    if fixture["signer"] == "delegate":
        key = private_key(algorithm)
        delegate = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "Private OCSP responder")])
        signer = (builder(delegate, key)
                  .add_extension(x509.ExtendedKeyUsage([ExtendedKeyUsageOID.OCSP_SIGNING]), critical=True)
                  .add_extension(x509.OCSPNoCheck(), critical=False)
                  .sign(ca_key, hashes.SHA256()))
    revoked = fixture["status"] == "revoked"
    status = ocsp.OCSPCertStatus.REVOKED if revoked else ocsp.OCSPCertStatus.GOOD
    response = (ocsp.OCSPResponseBuilder()
                .add_response(cert=server, issuer=issuer, algorithm=hashes.SHA1(), cert_status=status,
                              this_update=now - timedelta(minutes=5), next_update=now + timedelta(hours=2),
                              revocation_time=now - timedelta(minutes=10) if revoked else None,
                              revocation_reason=x509.ReasonFlags.cessation_of_operation if revoked else None)
                .responder_id(ocsp.OCSPResponderEncoding.HASH, signer)
                .certificates([signer]).sign(key, hashes.SHA256()).public_bytes(pem.Encoding.DER))
    # Verify the chain, signature and actual result independently of the driver.
    (root / "response.der").write_bytes(response)
    result = subprocess.run(["openssl", "ocsp", "-CAfile", "ca.pem", "-issuer", "ca.pem", "-cert",
                             "leaf.pem", "-respin", "response.der", "-no_nonce"], cwd=root, timeout=5,
                            capture_output=True, check=True)
    if ("leaf.pem: " + fixture["status"]).encode() not in result.stdout:
        raise Violation("unexpected issuer status")
    return server.serial_number, response


class StatusHandler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send_status(self, data):
        from cryptography.x509.ocsp import load_der_ocsp_request
        if load_der_ocsp_request(data).serial_number != self.server.serial:
            raise ValueError("unexpected certificate")
        self.server.requests += 1
        self.send_response(200)
        self.send_header("Content-Type", "application/ocsp-response")
        self.send_header("Content-Length", str(len(self.server.response)))
        self.end_headers()
        self.wfile.write(self.server.response)

    def do_POST(self):
        size = int(self.headers.get("Content-Length", 0))
        if self.path != "/status" or not 0 < size <= 4096:
            raise ValueError("unexpected status request")
        self.send_status(self.rfile.read(size))

    def do_GET(self):
        if not self.path.startswith("/status/") or len(self.path) > 4096:
            raise ValueError("unexpected status request")
        self.send_status(base64.b64decode(unquote(self.path[8:]), validate=True))


class StatusServer(HTTPServer):
    allow_reuse_address = False
    requests = 0
    failed = False

    def get_request(self):
        conn, addr = super().get_request()
        conn.settimeout(4)
        return conn, addr

    def handle_error(self, request, address):
        self.failed = True


@contextmanager
def responder(root, fixture):
    # Keep an unavailable endpoint bound but never listening. Nothing else can claim it.
    with StatusServer(("127.0.0.1", 0), StatusHandler, bind_and_activate=False) as server:
        server.server_bind()
        server.serial, server.response = issue(root, fixture, server.server_port)
        if server.response is None:
            yield server
            return
        server.server_activate()
        thread = Thread(target=server.serve_forever, args=(0.03,))
        thread.start()
        try:
            yield server
        finally:
            server.shutdown()
            thread.join()


def probe(root, port, serial):
    """Ask OpenSSL for the actual staple on the fresh server before any C driver call."""
    proc = subprocess.run(["openssl", "s_client", "-connect", f"127.0.0.1:{port}", "-status",
                           "-verify_ip", "127.0.0.1", "-CAfile", "ca.pem", "-verify_return_error"],
                          cwd=root, input=b"", capture_output=True, timeout=6, check=True)
    lines = [line.strip().lower() for line in proc.stdout.decode("ascii", "replace").splitlines()]
    if "ocsp response: no response sent" in lines:
        return None
    if "ocsp response status: successful (0x0)" not in lines:
        raise Violation("unexpected OCSP response status")
    numbers = [int(s.split(": ", 1)[1], 16) for s in lines if s.startswith("serial number: ")]
    status = [s.split(": ", 1)[1] for s in lines if s.startswith("cert status: ")]
    if numbers[:1] != [serial] or status not in (["good"], ["revoked"]):
        raise Violation("unexpected stapled certificate identity or status")
    return status[0]
