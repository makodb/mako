"""OIDC file providers in a private client fixture. Only opaque labels reach the peer."""

from . import fail_points, oidc
from .client import Call, ComparedCall
from .driver_helpers import Program
from .terms import Contains, require


SUITE = "oidc-files"
VARIABLES = {"test": "OIDC_TOKEN_FILE", "azure": "AZURE_FEDERATED_TOKEN_FILE",
             "aws": "AWS_WEB_IDENTITY_TOKEN_FILE"}
CASES = {"test": ["test"], "aks": ["azure"], "eks": ["aws"],
         "both": ["aws", "azure"], "refresh": ["azure"]}


def provider(environment, sources):
    """Select the documented input by presence, independently of variable order."""
    require(environment in ("test", "k8s") and set(sources) <= set(VARIABLES), "registered file provider")
    if environment == "test":
        return "test" if "test" in sources else None
    return next((k for k in ("azure", "aws") if k in sources), "serviceAccount")


def outcome(labels, refresh=False):
    if not labels:
        return Contains({"files": [], "wire": ["hello"], "success": False, "authError": True,
                         "finds": [], "activations": 0})
    return Contains({"files": labels, "wire": ["hello", "saslStart", "find"] +
                     (["saslStart", "find"] if refresh else []), "success": True, "authError": False,
                     "finds": ["find"] * (1 + int(refresh)), "activations": int(refresh)})


def history(case):
    require(case in CASES, "registered OIDC file case")
    environment = "test" if case == "test" else "k8s"
    refresh = case == "refresh"
    sources = list(CASES[case])
    req = {**oidc.operation(0).request, "environment": environment, "files": sources, "refresh": refresh}
    key = "client.oidc_file_" + case
    selected = provider(environment, sources)
    expected = outcome([selected] + (["updated"] if refresh else []), refresh)
    step = Call((key,), "find", req, expected)
    if case in ("both", "test"):
        step = ComparedCall.alongside(step, key + "_c", outcome(["aws"] if case == "both" else []))
    return Program("oidc_file_" + case, (step,), fail_points.PROFILE, SUITE, 0)


def histories():
    return [history(case) for case in CASES]
