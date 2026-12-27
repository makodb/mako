"""Public local key-vault timeout cases, isolated from automatic query analysis."""

from . import fail_points, server_faults, server_retries, server_routers
from .driver_helpers import Program
from .pool_events import Check
from .timeout_prose import OPTIONS

SUITE = "timeout-key-vault"
ACTIONS = ("create", "encrypt", "decrypt")
PROFILES = (fail_points.PROFILE, server_faults.PROFILE, server_routers.PROFILE)
ALGORITHM = "AEAD_AES_256_CBC_HMAC_SHA_512-Deterministic"
NAMESPACE = "keyvault.datakeys"


def history(profile, action):
    command = "insert" if action == "create" else "find"
    req = {"observer": "node", "keyVault": NAMESPACE, "action": action, "options": OPTIONS,
           "timeoutMS": 10, "provider": "local", "fixture": "LOCAL_MASTERKEY",
           "install": server_retries.fail(command, blockConnection=True, blockTimeMS=15),
           "off": server_faults.OFF}
    if action != "create":
        req.update(value="hello", algorithm=ALGORITHM)
    expected = {"ready": True, "timeout": True, "subtypes": [4, 6][:ACTIONS.index(action)],
                "reopened": action == "decrypt", "events": [command], "faults": 1}
    step = Check(command, req, ("client.timeout_vault_" + action,), expected)
    name = "vault_deadline_" + profile.replace("-", "_") + "_" + action
    return Program(name, (step,), profile, SUITE, 3)


def histories():
    return [history(profile, action) for profile in PROFILES for action in ACTIONS]
