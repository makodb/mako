"""Only operate on the private standalone's disposable TLS files."""

import log_target
import transport
import wire
from mongo80 import certificates, operational_options, replica, rotation, rotation_option_pairs
from mongo80.terms import Violation, same_pattern


def active_log(deployment):
    active = log_target.capture(deployment).files.get(rotation.ACTIVE)
    if active is None:
        raise Violation("no private server log")
    return active.content


def perform(deployment, connection, index, step, env):
    if deployment.profile != replica.CERTS:
        raise ValueError("unexpected certificate deployment")
    private = deployment.data / "transport"
    if step.command == "hello":
        def hello(stream):
            certificates.peer(step, stream.getpeercert(binary_form=True),
                              (private / "server.der").read_bytes(), (private / "next.der").read_bytes())
            return wire.exchange(stream, index, step, env)

        if certificates.new_connection(step):
            with transport.connect(deployment.port, deployment.trust) as fresh:
                return hello(fresh)
        return hello(connection)
    if step.command != certificates.COMMAND:
        raise ValueError("unexpected TLS file operation")
    if (step in operational_options.attempts(certificates.schedule("replace").steps[1])
            or same_pattern(step, rotation_option_pairs.reload().steps[1])):
        return wire.exchange(connection, index, step, env)
    server = private / "server.pem"
    if "cert.missing" in step.rules:
        server.unlink()
    elif "cert.invalid" in step.rules:
        # Install a controlled empty bundle without modifying the current inode.
        invalid = private / "empty.pem"
        invalid.touch(mode=0o600, exist_ok=False)
        invalid.replace(server)
    elif "cert.reload" in step.rules:
        (private / "next.pem").replace(server)
    else:
        raise ValueError("missing TLS file action")
    before = active_log(deployment) if "cert.message" in step.rules else None
    matched = wire.exchange(connection, index, step, env)
    if before is not None:
        certificates.logged(step, before, active_log(deployment))
    return matched
