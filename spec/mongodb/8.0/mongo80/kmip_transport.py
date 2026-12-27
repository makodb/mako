"""KMS transport under the C connect callback with a private KMIP peer.

Successful authentication reaches the first application byte. The
peer then closes, so no request is fulfilled and no key is stored.
"""

from . import key_vault
from .client import Call
from .terms import Contains, require


HOST = "kmip.example.test"
ROUTES = ("local", "http", "https")
CASES = ("valid", "named", "wrong-name", "wrong-ca", "no-client")
AUTH = "client.kmip_mutual_tls"
TRUST = "client.kmip_tls_reject"
HTTP = "client.kmip_http_tunnel"
HTTPS = "client.kmip_https_tunnel"
STOP = "client.kmip_closed"
SUITE = "kmip-transport"


def transport(route, fixture):
    require(route in ROUTES and fixture in CASES, "local KMIP route and certificate choice")
    authenticated = fixture in ("valid", "named")
    return {"names": [HOST], "proxyNames": ["localhost"] if route == "https" else [],
            "tunnels": int(route != "local"), "clients": int(authenticated), "requests": int(authenticated),
            "accepted": 1, "callbacks": 1, "streams": 1}


def program(route, fixture):
    receipt = transport(route, fixture)
    rules = [AUTH if fixture in ("valid", "named") else TRUST, STOP]
    if route != "local":
        rules.append(HTTP if route == "http" else HTTPS)
    req = {"api": "mongoc_client_encryption_create_datakey", "kmipStream": True,
           "route": route, "fixture": fixture}
    expect = Contains({**receipt, "success": False, "error": True, "stored": 0, "events": []})
    return key_vault.Program("kmip-" + route + "-" + fixture, (Call(tuple(rules), None, req, expect),),
                             key_vault.PROFILE)


def histories():
    return [program(route, fixture) for route in ROUTES for fixture in CASES]
