"""Observe termination only on a process owned by the shutdown profile."""

import socket
import subprocess

import wire
from mongo80 import lifecycle
from mongo80.terms import ProcessExit, Violation, check


def execute(deployment, connection, number, step, env):
    if (deployment.profile != lifecycle.PROFILE or type(step.expect) is not ProcessExit
            or step.command != "shutdown" or step.request.get("$db") != "admin"):
        raise ValueError("expected an owned shutdown operation")
    endpoint = deployment.endpoint
    if endpoint.stopped or endpoint.proc.poll() is not None:
        raise Violation("target terminated before its shutdown command")
    wire.dispatch(connection, number, step, env)
    connection.settimeout(35)
    reply = None
    if connection.recv(1, socket.MSG_PEEK):
        # A partial message is an error, even if the process then exits.
        reply = wire.receive(connection, number)
        check(step.expect.optional_reply, reply, {})
    if connection.recv(1):
        raise Violation("unexpected data after shutdown response")
    try:
        status = endpoint.proc.wait(timeout=20)
    except subprocess.TimeoutExpired as error:
        raise Violation("owned process did not exit after closing the connection") from error
    lifecycle.verify(step, reply, True, status)
    endpoint.stopped = True
