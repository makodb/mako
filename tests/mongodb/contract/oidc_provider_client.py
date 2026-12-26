"""A single public PyMongo read with fixture files and a closed HTTP substitute."""

import io
import json
import sys
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.parse import parse_qs, urlsplit

from mongo80 import oidc, oidc_providers as model
import pool_target


ERROR = "local-provider-unavailable"
TAGS = {"azure": 5, "gcp": 6}


def request_sample(req, request, timeout):
    """Only inspect request shape. No HTTP transport is opened."""
    address = urlsplit(request.full_url)
    params = parse_qs(address.query, keep_blank_values=True)
    headers = {k.lower(): v for k, v in request.header_items()}
    if req["properties"]["ENVIRONMENT"] == "azure":
        query = {"api-version": ["2018-02-01"], "resource": [model.RESOURCE]}
        if req["username"]:
            query["client_id"] = [req["username"]]
        matched = headers.get("accept") == "application/json" and headers.get("metadata") == "true"
    else:
        query = {"audience": [model.RESOURCE]}
        matched = headers.get("metadata-flavor") == "Google"
    return {"method": request.get_method(), "query": query == params and not address.fragment,
            "headers": matched, "bounded": type(timeout) in (int, float) and 0 < timeout <= 60}


def simulate(req, requests):
    provider = req["properties"]["ENVIRONMENT"]

    def response(request, *, timeout=None):
        requests.append(request_sample(req, request, timeout))
        if provider not in TAGS:
            raise ValueError("unexpected HTTP call from a file provider")
        if req["case"].endswith("_exception"):
            raise HTTPError("https://fixture.invalid/", 503, "Unavailable", {}, io.BytesIO(ERROR.encode()))
        status = 503 if req["case"].endswith("_error") else 200
        body = f"local-protocol-fixture-{TAGS[provider]}"
        if status == 503:
            body = ERROR
        elif provider == "azure":
            body = json.dumps({"access_token": body, "expires_in": "3600"})
        local = io.BytesIO(body.encode())
        local.status = status
        return local

    return response


def restrict(port):
    def allow_local(event, args):
        if event == "socket.connect" and args[1] != ("127.0.0.1", port):
            raise PermissionError("private peer only")
        if event == "socket.getaddrinfo" and args[0] not in ("127.0.0.1", b"127.0.0.1"):
            raise PermissionError("no external DNS")
    sys.addaudithook(allow_local)


def run(case, port):
    if type(port) is not int or not 0 < port < 65536:
        raise ValueError("expected a private client port")
    req = model.history(case).steps[0].request
    restrict(port)
    pool_target.prepare(True)
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError

    requests = []
    reported = False
    with patch("urllib.request.urlopen", simulate(req, requests)):
        try:
            with MongoClient("127.0.0.1", port, authSource="$external", authMechanism=oidc.LOGIN,
                             authMechanismProperties=req["properties"], username=req["username"],
                             retryReads=False, retryWrites=False, appname=oidc.APP, directConnection=True,
                             connectTimeoutMS=3000, serverSelectionTimeoutMS=3500, socketTimeoutMS=4500) as client:
                list(client[oidc.DB][oidc.COLL].find({}))
            outcome = "ok"
        except (PyMongoError, ValueError, OSError) as exc:
            outcome = "error"
            reported = ERROR in str(exc)
    return {"result": outcome, "reportedBody": reported, "requests": requests}


if __name__ == "__main__":
    print(json.dumps(run(sys.argv[1], int(sys.argv[2]))))
