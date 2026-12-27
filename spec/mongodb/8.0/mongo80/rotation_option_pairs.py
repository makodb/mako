"""String type controls on a private log and a private TLS deployment."""

from dataclasses import replace

from . import certificates, replica, rotation, routing
from .option_pairs import rejection
from .terms import History, SourceReview, ok


SUITE = "rotation-option-types"
PREFIX = "rotation_type_"
SCOPE = {"logRotate": ("comment",), certificates.COMMAND: ("message",)}
FILES = "option.rotation_files"


def logging():
    base = rotation.diagnostic(rotation.REOPEN, "server", True)
    control = base.steps[3]
    bad = rejection(routing.WIRE, control.request, "comment", "option.rotation_comment")
    rejected = replace(bad, rules=(*bad.rules, FILES), review=SourceReview("option.rotation_generic", ok()))
    return replace(base, name=PREFIX + "log", steps=(*base.steps, rejected))


def reload():
    initial, control, held, fresh = certificates.schedule("message").steps
    bad = rejection(routing.WIRE, control.request, "message", "option.rotation_message")
    retained = certificates.probe("cert.retain")
    return History(PREFIX + "cert", (initial, bad, held, retained, control, held, fresh), replica.CERTS)


def independent(plan, index):
    # Files and peer identities must be observed at every boundary.
    return False


def histories(*, driver):
    if not driver:
        yield logging()
        yield reload()
