"""Own three local data-bearing processes of exactly one implementation."""

from contextlib import ExitStack
import os
import secrets
import selectors
import subprocess
import time

from mongo80 import replica, voters
import targets
import wire


class Group:
    profile = replica.VOTERS

    def __init__(self, target, binary, data):
        if target not in ("mongodb", "durable"):
            raise ValueError("three voters require persistent storage")
        self.target, self.binary, self.data = target, binary, data
        self.ports = tuple(targets.available_port() for _ in range(3))
        self.addresses = tuple(f"localhost:{port}" for port in self.ports)
        self.raft = ",".join(f"{host}@127.0.0.1:{targets.available_port()}" for host in self.addresses)
        self.number = str(secrets.randbelow(2 ** 63 - 1) + 1)
        self.roles = None
        self.nodes = {}

    def launch(self, i, fresh):
        path = self.data / str(i)
        path.mkdir(exist_ok=not fresh)
        port = str(self.ports[i])
        args = [self.binary, "--replSet", replica.SET_NAME, "--oplogSize", str(replica.OPLOG_MB)]
        env = dict(os.environ)
        if self.target == "mongodb":
            args.extend(["--bind_ip", "127.0.0.1", "--port", port, "--dbpath", path,
                         "--logpath", path / "mongod.log", "--logappend",
                         "--wiredTigerCacheSizeGB", "0.25", "--nounixsocket"])
        else:
            args.extend(["--bind", "127.0.0.1:" + port, "--dbpath", path / "mako", "--makoRaftPeers", self.raft])
            if fresh:
                args.extend(["--makoRaftBootstrap", self.number])
                env["MAKO_MONGODB_REPORT_RAFT_LEADER"] = "1"
        with (path / "startup.log").open("ab") as log:
            self.nodes[i] = subprocess.Popen(args, env=env, stdin=subprocess.DEVNULL,
                                             stdout=subprocess.PIPE, stderr=log, bufsize=0)

    def ready(self, i):
        process = self.nodes[i]
        try:
            if self.target == "mongodb":
                targets.wait_for_mongodb(process, self.ports[i])
            elif targets.port_for_mako(process) != self.ports[i]:
                raise RuntimeError("unexpected voter address")
        except RuntimeError as error:
            detail = (self.data / str(i) / "startup.log").read_text()[-700:]
            raise RuntimeError(f"private voter {i} failed to start. {detail}") from error

    def initializer(self):
        if self.target == "mongodb":
            return 0
        # The local Raft group must already have a leader. The startup
        # notification chooses a listener, never a MongoDB reply or role.
        with selectors.DefaultSelector() as sel:
            for i, proc in self.nodes.items():
                sel.register(proc.stdout, selectors.EVENT_READ, i)
            for key, _ in sel.select(30):
                index = key.data
                line = key.fileobj.readline().decode().strip()
                if line == f"MAKO_MONGODB_RAFT_LEADER=127.0.0.1:{self.ports[index]}":
                    return index
                raise RuntimeError(f"unexpected voting group notification on member {index}")
        raise RuntimeError("no Raft bootstrap notification within 30 seconds")

    def __enter__(self):
        try:
            for i in range(3):
                self.launch(i, True)
            for i in range(3):
                self.ready(i)
            self.initiator = self.initializer()
            return self
        except BaseException as error:
            self.close()
            if isinstance(error, (RuntimeError, OSError, ValueError, subprocess.SubprocessError)):
                raise targets.StartupError("owned three-voter deployment did not start") from error
            raise

    def close(self):
        for proc in self.nodes.values():
            if proc.poll() is None:
                proc.terminate()
        deadline = time.monotonic() + 20
        late = []
        for i, proc in self.nodes.items():
            try:
                proc.wait(timeout=max(0, deadline - time.monotonic()))
            except subprocess.TimeoutExpired:
                late.append(i)
                proc.kill()
                proc.wait()
            proc.stdout.close()
        self.nodes.clear()
        if late:
            raise RuntimeError(f"voters failed to stop in time {late}")

    def __exit__(self, kind, *args):
        exited = [i for i, proc in self.nodes.items() if proc.poll() is not None]
        self.close()
        if exited and kind is None:
            raise RuntimeError(f"voters exited unexpectedly {exited}")

    def bindings(self):
        return voters.bindings(self.addresses, self.roles)

    def elect(self, step):
        deadline = time.monotonic() + 60
        with ExitStack() as sockets:
            peers = [sockets.enter_context(wire.connect(port)) for port in self.ports]
            while True:
                samples = [wire.observe(peer, 1, step, {}) for peer in peers]
                roles = voters.assignment(samples)
                if roles is not None:
                    return roles
                if time.monotonic() >= deadline:
                    raise TimeoutError("three voters did not elect a primary within 60 seconds")
                time.sleep(0.1)

    def select(self, step, env):
        if step.via == "initiator":
            return self.ports[self.initiator]
        if self.roles is None:
            if step.command != "hello":
                raise ValueError("voter discovery required before application requests")
            self.roles = self.elect(step)
            env.update(self.bindings())
        return self.ports[self.roles[step.via]]
