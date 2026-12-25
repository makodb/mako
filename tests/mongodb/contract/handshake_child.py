"""Isolated PyMongo process. The environment is set before importing either wheel."""

import hashlib
from pathlib import Path
import sys


def main():
    port, mongo, pymongo_hash, dns, dns_hash = sys.argv[1:]
    for path, digest in ((mongo, pymongo_hash), (dns, dns_hash)):
        if hashlib.sha256(Path(path).read_bytes()).hexdigest() != digest:
            raise ValueError("unexpected handshake observer wheel")
    sys.path[:0] = [mongo, dns]
    from pymongo import MongoClient
    with MongoClient("127.0.0.1", int(port), directConnection=True, serverMonitoringMode="poll",
                     serverSelectionTimeoutMS=4000, connectTimeoutMS=4000, socketTimeoutMS=4000) as client:
        hello = client.admin.command("hello")
        if hello.get("ok") != 1 or hello.get("isWritablePrimary") is not True:
            raise ValueError("unexpected response to explicit hello")
    print("hello")


if __name__ == "__main__":
    main()
