"""Isolated file and in-memory provider responses at the public PyMongo client."""

from . import fail_points, oidc
from .client import Call, ComparedCall
from .driver_helpers import Program
from .pool_events import Check
from .terms import Contains, require


SUITE = "oidc-providers"
KUBERNETES = {"aks": "azure", "eks": "aws", "both": "azure"}
CASES = ("test", *KUBERNETES, "azure", "azure_user", "gcp", "azure_error",
         "gcp_error", "azure_exception", "gcp_exception")
RESOURCE = "urn:fixture/resource?key=a&b=c"
USERNAME = "fixture-id"


def history(case):
    require(case in CASES, "registered OIDC provider case")
    provider = "k8s" if case in KUBERNETES else case.split("_")[0]
    properties = {"ENVIRONMENT": provider}
    metadata = provider in ("azure", "gcp")
    if metadata:
        properties["TOKEN_RESOURCE"] = RESOURCE
    error = case.endswith(("_error", "_exception"))
    req = {"case": case, "properties": properties, "username": USERNAME if case == "azure_user" else None,
           "database": oidc.DB, "collection": oidc.COLL, "command": oidc.FIND}
    response = {"result": "error" if error else "ok", "wire": [] if error else ["saslStart", "find"],
                "labels": [] if error else [KUBERNETES.get(case, provider)],
                "requests": [{"method": "GET", "query": True, "headers": True, "bounded": True}] if metadata else []}
    name = "oidc_provider_" + case
    key = "client." + name
    if error:
        base = Call((key,), "find", req, Contains(response))
        step = ComparedCall.alongside(base, key + "_body", Contains({"reportedBody": True}))
    else:
        step = Check("find", req, (key,), {**response, "reportedBody": False})
    return Program(name, (step,), fail_points.PROFILE, SUITE, 0)


def histories():
    return [history(case) for case in CASES]
