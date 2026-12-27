"""Start exactly one isolated target and own its process for the whole run."""

from contextlib import contextmanager, ExitStack, nullcontext
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import selectors
import signal
import shutil
import socket
import subprocess
import tarfile
import tempfile
from threading import Lock
import time

from sources import CACHE, HOME, obtain
import transport
from mongo80 import catalog_storage, external_pipes, index_forms, query_telemetry, search_service
import pipe_target
import search_target
from mongo80 import configured, fail_points, fusion_cases, lifecycle, measurements, owners, replica, rotation
from mongo80 import boundaries, compression_ping, ocsp_prose, oidc, server_faults, server_routers, wire_compression


def build_mako(memory, offline, *, boundaries=False):
    if memory and boundaries:
        raise ValueError("commit boundaries require durable storage")
    env = dict(os.environ)
    if fast := env.get("MAKO_MONGODB_FAST_TARGET_DIR"):
        env.update(CARGO_TARGET_DIR=fast, CARGO_INCREMENTAL="1",
                   CARGO_PROFILE_DEV_DEBUG="0", CARGO_PROFILE_TEST_DEBUG="0")
    args = ["cargo", "build", "--manifest-path", "crates/Cargo.toml", "--locked",
            "-p", "mako-mongodb"]
    if offline:
        args.append("--offline")
    if boundaries:
        args.extend(["--features", "test-memory", "--example", "contract_commit"])
        path = "examples/contract_commit"
    elif memory:
        # The ephemeral test executable is identified by its binary digest.
        # Do not invalidate its Cargo cache on specification-only commits.
        env.setdefault("MAKO_MONGODB_SOURCE_REVISION", "unversioned-contract-memory")
        args.extend(["--features", "test-memory", "--example", "contract_memory"])
        path = "examples/contract_memory"
    else:
        args.extend(["--bin", "mako-mongodb"])
        path = "mako-mongodb"
    result = subprocess.run(args, env=env, stderr=subprocess.PIPE, text=True)
    if result.returncode:
        raise RuntimeError(f"Mako build failed\n{result.stderr[-3500:]}")
    return Path(env["CARGO_TARGET_DIR"]) / "debug" / path


def mongodb_binary(offline, program="mongod"):
    if program not in ("mongod", "mongos"):
        raise ValueError("unknown MongoDB process")
    spec = json.loads((HOME.parent / "reference.json").read_text())["mongodb"]
    if not spec["version"].startswith("8.0."):
        raise ValueError("expected a MongoDB 8.0 release")
    archive = CACHE.parent / "mongo-tools" / f"mongodb-{spec['version']}.archive"
    obtain(archive, spec["url"], spec["sha256"], offline)
    path = CACHE / "bin" / spec["sha256"] / program
    if not path.is_file():
        path.parent.mkdir(parents=True, exist_ok=True)
        with tarfile.open(archive) as tar, tempfile.TemporaryDirectory(dir=path.parent) as tmp:
            [info] = [m for m in tar if m.isfile() and m.name.endswith("/bin/" + program)]
            binary = Path(tmp) / program
            with tar.extractfile(info) as source, binary.open("wb") as dest:
                shutil.copyfileobj(source, dest)
            binary.chmod(0o755)
            binary.replace(path)
    return path


def binary_for(target, offline):
    if target == "mongodb":
        return mongodb_binary(offline)
    if target not in ("memory", "durable"):
        raise ValueError("unknown target")
    return build_mako(target == "memory", offline)


def binary_id(binary):
    with binary.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def freeze_executable(binary, directory):
    """Later Cargo builds cannot replace the executable used on a restart."""
    dest = directory / binary.name
    with binary.open("rb") as src, dest.open("xb") as out:
        shutil.copyfileobj(src, out, length=1024 * 1024)
    dest.chmod(0o500)
    return dest


def port_for_mako(proc, role="LISTEN"):
    with selectors.DefaultSelector() as selector:
        selector.register(proc.stdout, selectors.EVENT_READ)
        if not selector.select(30):
            raise RuntimeError("Mako startup timed out")
        line = proc.stdout.readline().decode().strip()
    prefix = f"MAKO_MONGODB_{role}=127.0.0.1:"
    if not line.startswith(prefix):
        raise RuntimeError(f"unexpected Mako startup {line!r}")
    port = int(line[len(prefix):])
    if not 0 < port <= 65535:
        raise RuntimeError("missing Mako loopback port")
    return port


_port_lock = Lock()
_assigned_ports = set()


@contextmanager
def reserved_port():
    """Keep the kernel reservation until the caller is ready to launch."""
    for _ in range(64):
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
            with _port_lock:
                if port in _assigned_ports:
                    continue
                _assigned_ports.add(port)
            yield port
            return
    raise RuntimeError("could not allocate a distinct loopback port")


def available_port():
    with reserved_port() as port:
        return port


MONGO_START_SECONDS = 40


class MongoReadinessError(RuntimeError):
    """Carry only a numeric process status or a missed readiness deadline."""

    def __init__(self, status):
        if status is None:
            detail = f"no MongoDB listener within {MONGO_START_SECONDS} seconds"
        elif type(status) is int:
            detail = f"MongoDB process exited before readiness (status {status})"
        else:
            raise TypeError("numeric exit status required")
        super().__init__(detail)


def wait_for_mongodb(proc, port):
    deadline = time.monotonic() + MONGO_START_SECONDS
    while True:
        status = proc.poll()
        if status is not None or time.monotonic() >= deadline:
            raise MongoReadinessError(status)
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.25):
                return port
        except OSError:
            time.sleep(0.05)


@dataclass
class Endpoint:
    proc: subprocess.Popen
    port: int
    interrupted: bool = False
    router_port: int | None = None
    stopped: bool = False
    second_router: int | None = None


class StartupError(RuntimeError):
    """A newly started or restarted process could not serve the next step."""

    @classmethod
    def readiness(cls, context, cause):
        # The mongod launcher may attach private log excerpts to its
        # outer exception. Preserve the structured reason alone. TLS
        # deliberately suppresses its exception chain.
        if not isinstance(cause, MongoReadinessError):
            cause = cause.__cause__
        if isinstance(cause, MongoReadinessError):
            return cls(f"{context} ({cause})")
        return cls(context)


class Deployment:
    """Own one target and its routers. Usually stop the routers first."""

    def __init__(self, target, binary, data, profile="standalone", *, large_transaction=False,
                 api_fixture=False):
        if type(api_fixture) is not bool or api_fixture and (
                target != "mongodb" or profile not in ("standalone", "secure", "replica", replica.ROUTER, replica.SHARDS)):
            raise ValueError("required API controls need a private MongoDB deployment")
        self.api_fixture = api_fixture
        self.large_transaction = large_transaction
        self.target = target
        self.profile = profile
        self.binary = binary
        self.data = data
        self.stack = ExitStack()

    def __enter__(self):
        try:
            self._start()
        except BaseException:
            self.stack.close()
            raise
        return self

    def _start(self, replica_port=None):
        try:
            if self.profile in replica.MULTI_SHARD:
                self._start_shards(replica_port)
            elif self.profile == search_service.PROFILE:
                self.search = self.stack.enter_context(search_target.listen())
                child = server(self.target, self.binary, self.data, self.profile, search_port=self.search.port)
                self.endpoint = self.stack.enter_context(child)
            else:
                child = server(self.target, self.binary, self.data, self.profile, replica_port,
                               large_transaction=self.large_transaction, api_fixture=self.api_fixture)
                self.endpoint = self.stack.enter_context(child)
        except (OSError, RuntimeError, subprocess.SubprocessError, ValueError) as error:
            raise StartupError.readiness("owned process did not start", error) from error

    def _start_shards(self, replica_port):
        if self.profile == replica.CANDIDATE and self.target != "mongodb":
            raise ValueError("shard admission requires an isolated MongoDB role change")
        config_dir, shard_dir = self.data / "config", self.data / "shard"
        config_dir.mkdir(exist_ok=True)
        shard_dir.mkdir(exist_ok=True)
        # The config member and its embedded routers bind port zero.
        # Exclude the promised peer port until they have all bound.
        reservation = nullcontext(self.data_port) if replica_port else reserved_port()
        with reservation as port:
            self.endpoint = self.stack.enter_context(server(
                self.target, self._config_program(replica_port), config_dir, self.profile, replica_port, peer_port=port,
                api_fixture=self.api_fixture))
            if port in (self.port, self.endpoint.router_port, self.endpoint.second_router):
                raise RuntimeError("data member needs its own endpoint")
        # Keep every lifetime of the data member below the router in the
        # shutdown stack, even when only that member is replaced.
        self.shard_stack = self.stack.enter_context(ExitStack())
        options = {}
        if self.profile == replica.CANDIDATE:
            self.candidate_in_shard_mode = False
            options["unconverted"] = True
        self.shard = self.shard_stack.enter_context(server(
            self.target, self.binary, shard_dir, self.profile, port, peer_port=self.port, data_member=True,
            api_fixture=self.api_fixture, **options))
        if self.data_port != port:
            raise RuntimeError("unexpected data member endpoint")

    def change_candidate(self, to_shard):
        """Reopen the same unregistered replica at the same address with its new role."""
        if (self.target != "mongodb" or self.profile != replica.CANDIDATE or type(to_shard) is not bool
                or self.candidate_in_shard_mode == to_shard):
            raise ValueError("invalid shard candidate transition")
        previous, port = self.shard, self.data_port
        self.shard_stack.close()
        if previous.proc.returncode != 0:
            raise StartupError("candidate failed to shut down cleanly")
        try:
            self.shard = self.shard_stack.enter_context(server(
                self.target, self.binary, self.data / "shard", self.profile, port,
                peer_port=self.port, data_member=True, unconverted=not to_shard))
        except (OSError, RuntimeError, subprocess.SubprocessError, ValueError) as error:
            raise StartupError.readiness("candidate failed to restart in the requested role", error) from error
        if self.data_port != port:
            raise StartupError("candidate address changed during role conversion")
        self.candidate_in_shard_mode = to_shard

    def _config_program(self, replica_port):
        return self.binary

    @property
    def data_port(self):
        return self.shard.port

    def __exit__(self, *exc):
        return self.stack.__exit__(*exc)

    @property
    def port(self):
        return self.endpoint.port

    def router_options(self, *, second):
        control = self.profile in (server_routers.PROFILE, replica.PRESET) or self.api_fixture
        opts = {"controls": control, "proxy": None}
        if self.profile in replica.PROXIED:
            opts.update(controls=True, proxy=available_port())
            if second:
                self.second_proxy = opts["proxy"]
            else:
                self.first_proxy = opts["proxy"]
        if self.profile in (replica.AUTH_BALANCED, replica.SECURE_ROUTER):
            opts["transport_dir"] = self.data / "transport"
        return opts

    @property
    def router_port(self):
        if self.profile not in server_routers.ROUTED:
            raise ValueError("no router in this profile")
        if self.endpoint.router_port is None:
            if self.target != "mongodb":
                raise StartupError("missing embedded router")
            # Start the router only after the member has passed its
            # initiation, primary election and feature version checks.
            child = mongos(self.binary.with_name("mongos"), self.data, self.endpoint,
                           **self.router_options(second=False))
            try:
                self.router_stack = self.stack.enter_context(ExitStack())
                self.endpoint.router_port = self.router_stack.enter_context(child)
            except (OSError, RuntimeError, subprocess.SubprocessError, ValueError) as error:
                raise StartupError.readiness("private router did not start", error) from error
        return self.endpoint.router_port

    @property
    def router_ports(self):
        if self.profile not in (*server_routers.PAIRS, *replica.PROXIED, replica.SECURE_ROUTER):
            raise ValueError("a router pair requires its own topology")
        first = self.router_port
        if self.endpoint.second_router is None:
            if self.target != "mongodb":
                raise StartupError("missing second embedded router")
            try:
                directory = self.data / "second-router"
                directory.mkdir(exist_ok=True)
                child = mongos(self.binary.with_name("mongos"), directory, self.endpoint,
                               **self.router_options(second=True))
                self.endpoint.second_router = self.router_stack.enter_context(child)
            except (OSError, RuntimeError, subprocess.SubprocessError, ValueError) as error:
                raise StartupError.readiness("second private router did not start", error) from error
        ports = [self.port, first, self.endpoint.second_router]
        if self.profile == replica.SHARD_ROUTERS:
            ports.append(self.data_port)
        if len(set(ports)) != len(ports):
            raise StartupError("config member and both routers must be distinct")
        return first, self.endpoint.second_router

    @property
    def balanced(self):
        if self.profile not in replica.PROXIED or self.target != "mongodb":
            raise ValueError("load balancer requires its own MongoDB router pair")
        if not hasattr(self, "_listeners"):
            import balance_proxy
            self.router_ports  # start both services after config shard initiation
            ports = (self.first_proxy, self.second_proxy)
            self._listeners = {name: self.router_stack.enter_context(balance_proxy.listener(members))
                               for name, members in (("single", ports[:1]), ("multiple", ports))}
        return self._listeners

    @property
    def trust(self):
        if self.profile not in replica.TLS:
            raise ValueError("no test CA in this profile")
        return self.data / "transport" / "ca.pem"

    def transition_data(self, *, restore):
        """Interrupt or reopen only this deployment's private data member."""
        if self.profile != replica.SHARDS or restore != self.shard.interrupted:
            raise ValueError("invalid data member event")
        proc = self.shard.proc
        if not restore:
            if proc.poll() is not None:
                raise StartupError("data member exited before interruption")
            proc.kill()
            if proc.wait(timeout=15) != -signal.SIGKILL:
                raise StartupError("expected controlled data member interruption")
            self.shard.interrupted = True
            return
        if self.target == "memory" or proc.poll() != -signal.SIGKILL:
            raise ValueError("data member recovery requires an interrupted persistent process")
        port = self.data_port
        try:
            self.shard = self.shard_stack.enter_context(server(
                self.target, self.binary, self.data / "shard", self.profile, port,
                peer_port=self.port, data_member=True))
        except (OSError, RuntimeError, subprocess.SubprocessError, ValueError) as error:
            raise StartupError.readiness("data member failed to reopen", error) from error
        if self.data_port != port:
            raise StartupError("data member changed address")

    def reopen_member(self, member):
        """Interrupt one voter at commit dispatch and retain the other process."""
        if (self.profile != replica.SHARDS or self.target not in ("durable", "mongodb")
                or member not in ("data", "config")):
            raise ValueError("expected one owned persistent voter")
        if any(p.interrupted or p.stopped or p.proc.poll() is not None for p in (self.endpoint, self.shard)):
            raise StartupError("expected two live voters before interruption")
        if member == "data":
            survivor = self.endpoint
            self.transition_data(restore=False)
            self.transition_data(restore=True)
        else:
            survivor = self.shard
            port = self.port
            self.endpoint.proc.kill()
            if self.endpoint.proc.wait(timeout=15) != -signal.SIGKILL:
                raise StartupError("expected controlled config member interruption")
            self.endpoint.interrupted = True
            # The embedded router exits with its config member. The
            # separately owned router must follow the voter interruption.
            if self.target == "mongodb":
                self.router_stack.close()
            try:
                self.endpoint = self.stack.enter_context(server(
                    self.target, self.binary, self.data / "config", self.profile, port, peer_port=self.data_port))
            except (OSError, RuntimeError, subprocess.SubprocessError, ValueError) as error:
                raise StartupError.readiness("config member failed to reopen", error) from error
            if self.port != port:
                raise StartupError("config member changed address")
        if survivor.proc.poll() is not None:
            raise StartupError("other voter exited during single-member recovery")

    def reopen_oplog(self, plan, step):
        """An owned replica primary must exit normally before its next lifetime."""
        from mongo80 import oplog
        if (self.profile != "replica" or self.target == "memory" or type(step) is not oplog.CleanRestart
                or step.shutdown_signal != "SIGTERM" or type(step.exit_code) is not int or step.exit_code != 0
                or (step.startup_mb is not None and type(step.startup_mb) is not int)
                or plan not in oplog.orderly() or step not in plan.steps):
            raise ValueError("unregistered clean replica restart")
        port, proc = self.port, self.endpoint.proc
        if proc.poll() is not None:
            raise StartupError("replica primary exited before the shutdown request")
        proc.terminate()
        if proc.wait(timeout=60) != step.exit_code:
            raise StartupError("clean replica restart requires a successful exit")
        self.endpoint.stopped = True
        self.stack.close()
        self.endpoint = self.stack.enter_context(server(self.target, self.binary, self.data, self.profile, port,
                                                        oplog_mb=step.startup_mb))
        if self.port != port:
            raise StartupError("oplog restart changed the private address")

    def reopen(self, *, interrupting_commit=False):
        if self.target == "memory":
            raise ValueError("in-memory storage has no recovery profile")
        if interrupting_commit and self.profile != replica.SHARDS:
            raise ValueError("commit interruption requires two owned shards")
        proc = self.endpoint.proc
        if self.profile == lifecycle.PROFILE:
            if not self.endpoint.stopped or proc.poll() != 0:
                raise StartupError("clean restart requires verified termination")
            self.stack.close()
            self._start()
            return
        endpoints = [self.endpoint]
        if self.profile == replica.SHARDS:
            # During a commit, stopping the router first would insert a
            # shutdown delay before the voters receive the interruption.
            # Its context is released below after both voters have stopped.
            if self.target == "mongodb" and not interrupting_commit:
                self.router_stack.close()
            endpoints.append(self.shard)
        for member in endpoints:
            member.proc.kill()
        for member in endpoints:
            if member.proc.wait(timeout=15) != -signal.SIGKILL:
                raise StartupError("expected controlled interruption of the owned child process")
            member.interrupted = True
        self.stack.close()
        self._start(self.port if self.profile in replica.REOPEN else None)


@contextmanager
def mongos(binary, data, member, *, controls=False, proxy=None, transport_dir=None):
    """Route only to the owned config server on the loopback interface."""
    port = available_port()
    args = [binary, "--configdb", f"{replica.SET_NAME}/localhost:{member.port}",
            "--setParameter", "mongosShutdownTimeoutMillisForSignaledShutdown=250",
            "--bind_ip", "127.0.0.1", "--port", str(port), "--nounixsocket",
            "--logpath", data / "mongos.log", "--logappend"]
    if controls:
        args.extend(["--setParameter", "enableTestCommands=1"])
    if proxy is not None:
        if type(proxy) is not int or not 0 < proxy < 65536 or not controls:
            raise ValueError("invalid private load balancer port")
        if port == proxy:
            raise ValueError("load balancer requires a separate port")
        args.extend(["--setParameter", f"loadBalancerPort={proxy}"])
    if transport_dir is not None:
        if proxy is None:
            second = data.name == "second-router" and transport_dir == data.parent / "transport"
            if controls or not (second or transport_dir == data / "transport"):
                raise ValueError("unexpected private router transport")
            if second:
                from mongo80.router_cache import INTERVAL
                args.extend(["--setParameter", f"userCacheInvalidationIntervalSecs={INTERVAL}"])
        args.extend(["--keyFile", transport_dir / "member.key", "--tlsMode", "requireTLS",
                     "--tlsCAFile", transport_dir / "ca.pem", "--tlsCertificateKeyFile", transport_dir / "server.pem",
                     "--tlsAllowConnectionsWithoutCertificates"])
    with (data / "router-startup.log").open("wb") as output, subprocess.Popen(
            args, stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT) as proc:
        try:
            yield wait_for_mongodb(proc, port)
            if proc.poll() is not None:
                raise RuntimeError("private router exited during run")
        finally:
            # An in-flight commit can wait on the now interrupted config
            # server during graceful shutdown. Interrupt the owned router
            # too, but only after the controlled voter exit was verified.
            if member.interrupted:
                proc.kill()
            else:
                proc.terminate()
            try:
                status = proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise RuntimeError("private router failed to stop in time")
            if member.interrupted and status != -signal.SIGKILL:
                raise StartupError("expected controlled interruption of the owned router")


@contextmanager
def server(target, binary, data, profile, replica_port=None, *, peer_port=None, data_member=False,
           oplog_mb=replica.OPLOG_MB, search_port=None, unconverted=False, large_transaction=False, api_fixture=False):
    """Each target gets an empty temporary directory, never the user's data."""
    if type(large_transaction) is not bool or large_transaction and (target != "mongodb" or profile != "replica"):
        raise ValueError("large transaction requires the private reference replica")
    if type(unconverted) is not bool or unconverted and (
            target != "mongodb" or profile != replica.CANDIDATE or not data_member):
        raise ValueError("a regular candidate must be a private data replica")
    if ((oplog_mb is not None and type(oplog_mb) is not int)
            or (oplog_mb != replica.OPLOG_MB and (profile != "replica" or not replica_port
                                                  or oplog_mb not in (None, 1024)))):
        raise ValueError("unexpected startup oplog size outside a replica restart")
    log = data / "startup.log"
    if target == "mongodb":
        port = replica_port or available_port()
        args = [binary, "--bind_ip", "127.0.0.1", "--port", str(port),
                "--dbpath", data, "--logpath", data / "mongod.log", "--logappend",
                "--wiredTigerCacheSizeGB", "1" if large_transaction else "0.25", "--nounixsocket"]
    elif target == "durable":
        args = [binary, "--bind", f"127.0.0.1:{replica_port or 0}", "--dbpath", data / "mako"]
    elif target == "memory":
        args = [binary]
        if replica_port:
            args.extend(["--bind", f"127.0.0.1:{replica_port}"])
    else:
        raise ValueError("unknown target")
    if api_fixture:
        if target != "mongodb" or api_fixture is not True:
            raise ValueError("invalid API parameter control")
        args.extend(["--setParameter", "enableTestCommands=1"])
    if profile in replica.MULTI_SHARD:
        if type(peer_port) is not int or not 0 < peer_port < 65536 or (data_member and not replica_port):
            raise ValueError("expected owned peer listener")
    elif data_member or peer_port is not None:
        raise ValueError("second data member outside two-shard profile")
    if profile in replica.SETUPS or profile in (server_faults.PROFILE, server_routers.PROFILE):
        args.extend(["--replSet", owners.SET if data_member else replica.SET_NAME])
        if oplog_mb is not None:
            args.extend(["--oplogSize", str(oplog_mb)])
        if profile == server_faults.PROFILE:
            args.extend(["--setParameter", "enableTestCommands=1"])
        elif profile in (*replica.VAULT_PROFILES, replica.QUERYABLE):
            if target != "mongodb":
                raise ValueError("key vault requires the private MongoDB fixture")
            if profile == replica.VAULT_FAULTS:
                args.extend(["--setParameter", "enableTestCommands=1"])
        elif profile in (replica.SECURE, replica.AUTH_REPLICA):
            if profile == replica.AUTH_REPLICA:
                if target != "mongodb":
                    raise ValueError("authenticated control requires private MongoDB")
                args.extend(["--setParameter", "enableTestCommands=1"])
            args.extend(transport.arguments(data, member_key=target == "mongodb"))
        elif data_member:
            if not unconverted:
                args.append("--shardsvr")
            if target != "mongodb":
                args.extend(["--makoConfig", f"{replica.SET_NAME}/localhost:{peer_port}"])
        elif profile in server_routers.ROUTED:
            if profile in replica.PROXIED and target != "mongodb":
                raise ValueError("load balancer requires private MongoDB routers")
            if profile in (replica.AUTH_BALANCED, replica.SECURE_ROUTER):
                args.extend(transport.arguments(data, member_key=True))
            if profile == replica.PRESET:
                if target != "mongodb":
                    raise ValueError("preset router requires the private MongoDB fixture")
                args.extend(["--setParameter", "enableTestCommands=1"])
            args.extend(["--configsvr"] if target == "mongodb" else ["--makoRouter", "127.0.0.1:0"])
            if profile in server_routers.PAIRS and target != "mongodb":
                args.extend(["--makoSecondRouter", "127.0.0.1:0"])
                if profile == server_routers.PROFILE:
                    args.extend(["--setParameter", "enableTestCommands=1"])
            if profile in replica.MULTI_SHARD and target != "mongodb":
                args.extend(["--makoShard", f"{owners.SET}/localhost:{peer_port}"])
        elif profile == replica.STORE:
            from mongo80.session_store import REFRESH_MS
            args.extend(["--setParameter", f"logicalSessionRefreshMillis={REFRESH_MS}"])
        elif profile == replica.SAMPLING:
            from mongo80.observed_queries import SETTINGS
            for key, value in SETTINGS.items():
                args.extend(["--setParameter", f"{key}={value}"])
    elif profile in rotation.MODES or profile == replica.CERTS:
        if profile == replica.CERTS:
            args.extend(transport.arguments(data, replacement=True))
        else:
            args.extend(["--logRotate", rotation.MODES[profile]])
        if target != "mongodb":
            args.extend(["--logpath", data / rotation.ACTIVE, "--logappend"])
    elif profile == measurements.DRIVER:
        args.extend(["--setParameter", "ttlMonitorEnabled=false"])
    elif profile in (fail_points.PROFILE, oidc.PROFILE):
        if profile == oidc.PROFILE and target != "mongodb":
            raise ValueError("OIDC protocol controls require private MongoDB")
        args.extend(["--setParameter", "enableTestCommands=1"])
    elif profile == "configured":
        args.extend(configured.arguments())
    elif profile in ocsp_prose.PROFILES:
        if target != "mongodb":
            raise ValueError("private OCSP server requires MongoDB")
        root = data / "transport"
        args.extend(["--tlsMode", "requireTLS", "--tlsCAFile", root / "ca.pem",
                     "--tlsCertificateKeyFile", root / "server.pem", "--tlsAllowConnectionsWithoutCertificates",
                     "--setParameter", "ocspEnabled=" + ("true" if profile == ocsp_prose.STAPLED else "false")])
    elif profile in compression_ping.ENABLED:
        if target != "mongodb":
            raise ValueError("verbose compressor example requires private MongoDB")
        args.extend(compression_ping.arguments(profile))
    elif profile in wire_compression.CONFIGURED:
        if target != "mongodb":
            raise ValueError("server compressor selection requires private MongoDB")
        args.extend(wire_compression.arguments(profile))
    elif profile == fusion_cases.PROFILE:
        args.extend(fusion_cases.arguments())
    elif profile == catalog_storage.PROFILE:
        args.extend(["--setParameter", catalog_storage.FLAG + "=true"])
    elif profile == query_telemetry.PROFILE:
        args.extend(["--setParameter", query_telemetry.LIMIT + "=-1"])
    elif profile == search_service.PROFILE:
        if type(search_port) is not int or not 0 < search_port <= 65535:
            raise ValueError("private search peer missing")
        args.extend(["--setParameter", f"searchIndexManagementHostAndPort=127.0.0.1:{search_port}"])
        args.extend(["--setParameter", f"mongotHost=127.0.0.1:{search_port}"])
    elif profile == index_forms.PROFILE:
        args.extend(["--setParameter", index_forms.FLAG + "=true"])
    elif profile == external_pipes.PROFILE:
        args.extend(pipe_target.arguments(data))
    elif profile in boundaries.DEPTH_CONTROLS:
        args.extend(["--setParameter", "maxBSONDepth=" + str(boundaries.DEPTH_CONTROLS[profile])])
    elif profile == "no-scripting":
        args.append("--noscripting")
    elif profile == replica.AUTH_MATRIX:
        if target != "mongodb":
            raise ValueError("private TLS application matrix requires MongoDB")
        args.extend(["--networkMessageCompressors", "zlib"])
        args.extend(transport.arguments(data, client=True))
    elif profile in ("secure", replica.X509, replica.AUTH_SINGLE):
        # SCRAM negotiation and reconnect only require TLS and access control.
        # The separate monitoring suite uses MongoDB-only fault controls.
        if profile == replica.AUTH_SINGLE and target == "mongodb":
            args.extend(["--setParameter", "enableTestCommands=1"])
        args.extend(transport.arguments(data, client=profile == replica.X509))
    elif profile not in ("standalone", lifecycle.PROFILE):
        raise ValueError("unknown deployment profile")
    with log.open("wb") as stderr, subprocess.Popen(
            args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=stderr, bufsize=0) as proc:
        try:
            try:
                router = (port_for_mako(proc, "ROUTER")
                          if profile in server_routers.ROUTED and not data_member and target != "mongodb" else None)
                second = (port_for_mako(proc, "SECOND_ROUTER")
                          if profile in server_routers.PAIRS and not data_member and target != "mongodb" else None)
                ready = wait_for_mongodb(proc, port) if target == "mongodb" else port_for_mako(proc)
                if router == ready or second is not None and second in (ready, router):
                    raise RuntimeError("the member and router require distinct listeners")
            except RuntimeError as error:
                if profile in replica.TLS:
                    raise RuntimeError("private TLS deployment failed to start") from None
                details = log.read_text()[-1500:]
                if (data / "mongod.log").exists():
                    details += (data / "mongod.log").read_text()[-1500:]
                raise RuntimeError(f"{error}\n{details}") from error
            endpoint = Endpoint(proc, ready, router_port=router, second_router=second)
            yield endpoint
            if not endpoint.interrupted and not endpoint.stopped and proc.poll() is not None:
                raise RuntimeError(f"target exited during run ({proc.returncode})")
        finally:
            proc.stdin.close()
            if target != "memory" and proc.poll() is None:
                proc.terminate()
            try:
                proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise RuntimeError("target failed to stop in time")
