"""Own one voting group. Each optional topology has its own exact schedule."""

from contextlib import ExitStack
import os
import secrets
import select
import signal
import subprocess
import time

from mongo80 import catalog_storage, index_progress, live_quorum, primary_catchup, record_replication, replica, voters
from mongo80 import await_commit, ddl_backup, initial_sync, isolation_client, member_discovery, sync_chaining
from mongo80 import partition_source, retry_members, routed_isolation, session_preference
from mongo80 import reshard_recovery as recovery
from mongo80 import retry_timeouts as deadlines
from mongo80.terms import Step, Violation, check, ok, same_pattern
import targets
import partition_links
import wire


def require_pending(inflight, *, awaiting=False):
    if select.select(list(inflight.values()), [], [], 0)[0]:
        if awaiting:
            raise Violation("getMore completed or closed before release")
        raise Violation("index creation replied or closed before the quorum change")


def catchup_selection(group):
    if not any(p.name == primary_catchup.NAME or any(isinstance(s, primary_catchup.Controlled)
                                                    for s in p.steps) for p in group):
        return False
    if list(group) != [voters.bootstrap(), primary_catchup.history()]:
        raise ValueError("unexpected primary catch-up fixture")
    return True


def chaining_selection(group):
    from mongo80 import read_isolation
    if not any(isinstance(p, isolation_client.Program)
               or p.name in (sync_chaining.NAME, sync_chaining.DISABLED, *sync_chaining.PAUSED,
                             sync_chaining.LAGGED, *read_isolation.NAMES)
               or any(isinstance(s, (sync_chaining.Controlled, isolation_client.Controlled)) for s in p.steps)
               for p in group):
        return False
    plans = [*sync_chaining.histories(), *isolation_client.histories()]
    if not any(same_pattern(list(group), [voters.bootstrap(), plan]) for plan in plans):
        raise ValueError("unexpected chaining fixture")
    return True


def record_selection(group):
    if not any(p.name == record_replication.NAME or any("records.same" in s.rules for s in p.steps)
               for p in group):
        return False
    if not same_pattern(list(group), [voters.bootstrap(), record_replication.history()]):
        raise ValueError("unexpected record replication fixture")
    return True


def discovery_selection(group):
    from mongo80 import member_scan
    if not any(p.name == member_discovery.NAME or member_scan.selected(p) or any(isinstance(s, member_discovery.Greeting)
                                                     for s in p.steps) for p in group):
        return False
    if not member_scan.selection(group):
        raise ValueError("unexpected member discovery fixture")
    return True


def sync_selection(group):
    if not any(p.name == initial_sync.NAME or any(isinstance(s, initial_sync.Controlled)
                                                 for s in p.steps) for p in group):
        return False
    if not same_pattern(list(group), [initial_sync.history()]):
        raise ValueError("unexpected initial sync fixture")
    return True


def recovery_selection(group):
    if any(p.name == ddl_backup.NAME for p in group):
        if not same_pattern(list(group), [ddl_backup.history()]):
            raise ValueError("unexpected backup refinement fixture")
        return True
    if not any(p.name == recovery.NAME or any(isinstance(s, recovery.Controlled) for s in p.steps) for p in group):
        return False
    if not same_pattern(list(group), [recovery.history()]):
        raise ValueError("unexpected resharding recovery fixture")
    return True


def routed_lag_selection(group):
    if not any(p.name == routed_isolation.NAME or any(isinstance(s, routed_isolation.Controlled)
                                                     for s in p.steps) for p in group):
        return False
    if not same_pattern(list(group), [routed_isolation.history()]):
        raise ValueError("unexpected router replication fixture")
    return True


def timeout_selection(group):
    if not any(p.name == deadlines.NAME or any(type(s) is deadlines.Operation for s in p.steps) for p in group):
        return False
    if not same_pattern(list(group), [deadlines.history()]):
        raise ValueError("unexpected write concern timeout fixture")
    return True


def await_selection(group):
    if not any(p.name == await_commit.NAME or any(type(s) is await_commit.Controlled for s in p.steps)
               for p in group):
        return False
    if not same_pattern(list(group), [await_commit.history()]):
        raise ValueError("unexpected awaitData fixture")
    return True


def partition_selection(group):
    if not any(p.name in partition_source.NAMES or any(type(s) is partition_source.Isolated for s in p.steps)
               for p in group):
        return False
    selected = {p.name for p in group}
    if not same_pattern(list(group), [p for p in partition_source.histories() if p.name in selected]):
        raise ValueError("unexpected partitioned source fixture")
    return True


def require_session_group(group):
    if (not group or len({p.name for p in group}) != len(group)
            or not same_pattern(group[0], session_preference.bootstrap())
            or not all(session_preference.routed(p) and session_preference.registered(p) for p in group[1:])):
        raise ValueError("invalid session router group")


def deployment(target, binary, data, group):
    if any(p.name == session_preference.INIT or session_preference.routed(p) for p in group):
        require_session_group(group)
        if target != "mongodb":
            raise ValueError("routed cursor sessions require a private MongoDB group")
        return SessionGroup(target, binary, data)
    if any(retry_members.selected(p) for p in group):
        names = {p.name for p in group}
        if (target != "mongodb" or len(names) != len(group) or not same_pattern(group[0], voters.bootstrap())
                or not all(retry_members.registered(p) for p in group[1:])):
            raise ValueError("member retry needs a private MongoDB group")
        return RetryGroup(target, binary, data)
    if partition_selection(group):
        if len(group) != 1:
            raise ValueError("each partition needs its own private deployment")
        return PartitionGroup(target, binary, data, group[0].name)
    if await_selection(group):
        return AwaitGroup(target, binary, data)
    if timeout_selection(group):
        return TimeoutGroup(target, binary, data)
    if routed_lag_selection(group):
        return RoutedLagGroup(target, binary, data)
    if recovery_selection(group):
        return RecoveryGroup(target, binary, data, refinement=group[0].name == ddl_backup.NAME)
    if sync_selection(group):
        return InitialSyncGroup(target, binary, data)
    if discovery_selection(group):
        return DiscoveryGroup(target, binary, data)
    return Group(target, binary, data, catchup=catchup_selection(group), record_ids=record_selection(group),
                 chaining=chaining_selection(group))


class Group:
    profile = replica.VOTERS
    size = 3
    controlled_members = ()
    config_server = False

    def __init__(self, target, binary, data, *, catchup=False, record_ids=False, chaining=False):
        if chaining and (target != "mongodb" or catchup or record_ids):
            raise ValueError("chaining controls need a separate private MongoDB group")
        self.chaining = chaining
        if record_ids and (target != "mongodb" or catchup):
            raise ValueError("replicated record IDs require a separate private MongoDB group")
        self.record_ids = record_ids
        if catchup and target != "mongodb":
            raise ValueError("catch-up fixture requires a private MongoDB group")
        self.catchup = catchup
        if target not in ("mongodb", "durable"):
            raise ValueError("three voters require persistent storage")
        self.target, self.binary, self.data = target, binary, data
        self.ports = tuple(targets.available_port() for _ in range(self.size))
        self.addresses = tuple(f"localhost:{port}" for port in self.ports)
        self.raft = ",".join(f"{host}@127.0.0.1:{targets.available_port()}" for host in self.addresses)
        self.number = str(secrets.randbelow(2 ** 63 - 1) + 1)
        self.roles = None
        self.exclusions = {}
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
            if self.catchup or self.chaining or i in self.controlled_members:
                args.extend(["--setParameter", "enableTestCommands=1"])
            if self.config_server:
                args.extend(["--configsvr", "--setParameter", "enableTestCommands=1"])
            if self.record_ids:
                args.extend(["--setParameter", catalog_storage.FLAG + "=true"])
        else:
            args.extend(["--bind", "127.0.0.1:" + port, "--dbpath", path / "mako", "--makoRaftPeers", self.raft])
            if fresh:
                args.extend(["--makoRaftBootstrap", self.number])
                env["MAKO_MONGODB_REPORT_RAFT_LEADER"] = "1"
        # The Raft runtime also logs to stdout. A pipe read only at startup
        # would eventually block a live voter. Keep a fresh, private log
        # per process incarnation so stale notifications cannot be reused.
        with (path / "startup.log").open("wb") as log:
            self.nodes[i] = subprocess.Popen(args, env=env, stdin=subprocess.DEVNULL,
                                             stdout=log, stderr=log)

    def notification(self, role, members, timeout=30):
        deadline = time.monotonic() + timeout
        prefix = f"MAKO_MONGODB_{role}=".encode()
        with ExitStack() as logs:
            streams = {i: logs.enter_context((self.data / str(i) / "startup.log").open("rb")) for i in members}
            while True:
                for i, stream in streams.items():
                    if self.nodes[i].poll() is not None:
                        raise RuntimeError(f"voter {i} exited before {role}")
                    for _ in range(256):
                        offset = stream.tell()
                        line = stream.readline(65536)
                        if not line.endswith(b"\n"):
                            if len(line) == 65536:
                                raise RuntimeError("oversized startup log line")
                            stream.seek(offset)
                            break
                        if line.startswith(prefix):
                            if line.strip() != prefix + f"127.0.0.1:{self.ports[i]}".encode():
                                raise RuntimeError(f"unexpected {role} listener on voter {i}")
                            return i
                if time.monotonic() >= deadline:
                    raise RuntimeError(f"no voter {role} notification within {timeout} seconds")
                time.sleep(0.025)

    def ready(self, i):
        process = self.nodes[i]
        try:
            if self.target == "mongodb":
                targets.wait_for_mongodb(process, self.ports[i])
            else:
                self.notification("LISTEN", [i])
        except RuntimeError as error:
            detail = (self.data / str(i) / "startup.log").read_text()[-700:]
            raise RuntimeError(f"private voter {i} did not start ({error}, exit {process.poll()}). {detail}") from error

    def initializer(self):
        if self.target == "mongodb":
            return 0
        # The local Raft group must already have a leader. The startup
        # notification chooses a listener, never a MongoDB reply or role.
        return self.notification("RAFT_LEADER", self.nodes)

    def __enter__(self):
        try:
            for i in range(self.size):
                self.launch(i, True)
            for i in range(self.size):
                self.ready(i)
            self.initiator = self.initializer()
            return self
        except BaseException as error:
            self.close()
            if isinstance(error, (RuntimeError, OSError, ValueError, subprocess.SubprocessError)):
                raise targets.StartupError("owned voting group did not start") from error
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

    def transition(self, step):
        if type(step) in (primary_catchup.Controlled, sync_chaining.Controlled, isolation_client.Controlled):
            model = primary_catchup if self.catchup else sync_chaining if self.chaining else None
            plans = ([*model.histories(), *isolation_client.histories()] if model is sync_chaining else
                     [model.history()] if model is primary_catchup else ())
            if self.roles is None or not any(same_pattern(step, s) for plan in plans for s in plan.steps):
                raise ValueError("unexpected replication control")
            if type(step) is sync_chaining.Controlled and step.wait_seconds:
                time.sleep(step.wait_seconds)
            for i, control in enumerate(step.before, 1):
                port = self.ports[self.roles[control.via]]
                with wire.connect(port) as connection:
                    connection.settimeout(20)
                    command = Step((), control.request, control.expect)
                    value = wire.observe(connection, i, command, {})
                    check(control.expect, value, {}, "replication fixture " + command.command)
            return
        plans = (voters.loss(), *live_quorum.histories(), index_progress.history())
        if self.roles is None or step not in [s for plan in plans for s in plan.steps if s.member_event]:
            raise ValueError("unexpected voter transition")
        # The topology keeps three configured voters throughout. Interrupt
        # only the owned process in the original left secondary's slot.
        i = self.roles["left"]
        try:
            if step.member_event == "stop-left":
                proc = self.nodes.get(i)
                if proc is None or proc.poll() is not None:
                    raise ValueError("secondary already unavailable")
                proc.kill()
                if proc.wait(timeout=15) != -signal.SIGKILL:
                    raise RuntimeError("secondary was not interrupted as requested")
                del self.nodes[i]
            elif step.member_event == "restart-left" and i not in self.nodes:
                self.launch(i, False)
                self.ready(i)
            else:
                raise ValueError("invalid voter restart")
        except (RuntimeError, OSError, subprocess.SubprocessError) as error:
            raise targets.StartupError(f"voter {i} failed during {step.member_event} ({error})") from error

    def assignment(self, samples):
        return voters.assignment(samples)

    def elect(self, step):
        deadline = time.monotonic() + 60
        with ExitStack() as sockets:
            peers = [sockets.enter_context(wire.connect(port)) for port in self.ports]
            while True:
                samples = [wire.observe(peer, 1, step, {}) for peer in peers]
                roles = self.assignment(samples)
                if roles is not None:
                    return roles
                if time.monotonic() >= deadline:
                    raise TimeoutError("voters did not converge within 60 seconds")
                time.sleep(0.1)

    def select(self, step, env):
        if "voter.freeze" in step.rules or "voter.step_down" in step.rules:
            self.exclusions[step.via] = time.monotonic() + step.request[step.command]
        if step.via == "initiator":
            return self.ports[self.initiator]
        if self.roles is None:
            if step.command != "hello":
                raise ValueError("voter discovery required before application requests")
            self.roles = self.elect(step)
            env.update(self.bindings())
        return self.ports[self.roles[step.via]]

    def verify_window(self, step):
        if {"voter.successor", "voter.release", "voter.status"}.intersection(step.rules):
            if any(time.monotonic() >= deadline for deadline in self.exclusions.values()):
                raise TimeoutError("election exclusion expired before role checks finished")
        if "voter.release" in step.rules:
            self.exclusions.pop(step.via)


class RetryGroup(Group):
    controlled_members = (0, 1, 2)


class PartitionGroup(Group):
    """Two endpoints use fixed bridges. All contract reads go directly to owned processes."""

    controlled_members = (0, 1, 2)

    def __init__(self, target, binary, data, name):
        if target != "mongodb" or name not in partition_source.NAMES:
            raise ValueError("the isolated source selection requires private MongoDB processes")
        super().__init__(target, binary, data)
        self.plan = next(p for p in partition_source.histories() if p.name == name)
        self.links = partition_links.Links(self.ports)
        self.baseline = None
        self.samples = 0
        self.spread = None
        self.after = None
        self.refusals = None

    def __enter__(self):
        self.links.__enter__()
        self.addresses = self.links.addresses
        return super().__enter__()

    def close(self):
        try:
            super().close()
        finally:
            self.links.close()

    def transition(self, step):
        if (self.roles != {"primary": 0, "left": 1, "right": 2} or type(step) is not partition_source.Isolated
                or not any(same_pattern(s, step) for s in self.plan.steps)):
            raise ValueError("unexpected private source selection event")
        action = step.member_event
        if action == "disconnect":
            self.links.disconnect()
        elif action == "restore":
            self.refusals = self.links.restore()
        elif not self.links.cut:
            raise ValueError("source selection requires the disconnected pair")
        for i, control in enumerate(step.before, 1):
            with wire.connect(self.ports[self.roles[control.via]]) as connection:
                connection.settimeout(20)
                cmd = Step((), control.request, control.expect)
                wire.exchange(connection, i, cmd, {})
        if step.wait_seconds:
            start = time.monotonic_ns()
            time.sleep(step.wait_seconds)
            if action == "release":
                self.after = time.monotonic_ns() - start

    def verify_window(self, step):
        super().verify_window(step)
        self.links.verify()
        if "split.stale" in step.rules:
            now = time.monotonic_ns()
            if self.baseline is None:
                self.baseline = now
            elif step.member_event == "sample":
                self.samples += 1
                self.spread = now - self.baseline

    def observation(self):
        if self.refusals is None:
            raise Violation("no partition evidence")
        row = {"history": self.plan.name, "fromPrimary": self.refusals[0], "toPrimary": self.refusals[1]}
        if self.plan.name == partition_source.AUTOMATIC:
            return row
        if (self.samples != partition_source.SAMPLES
                or self.spread < partition_source.INTERVAL * self.samples * 10**9
                or self.after is None or self.after < partition_source.AFTER_SECONDS * 10**9):
            raise Violation("unconfirmed private isolation window")
        return {**row, "samples": self.samples + 1, "spanNS": self.spread, "afterReleaseNS": self.after}


class AwaitGroup(Group):
    """One active follower and three paused followers in an owned group."""

    size = len(await_commit.HOSTS)
    controlled_members = (1, 2, 3, 4)

    def __init__(self, target, binary, data):
        if target != "mongodb":
            raise ValueError("awaitData controls require a private MongoDB group")
        super().__init__(target, binary, data)
        self.enabled = {}
        self.started = self.releasing = None
        self.allowed = [s for s in await_commit.history().steps if s.before]

    def bindings(self):
        return await_commit.bindings(self.addresses)

    def assignment(self, samples):
        if len(samples) != self.size:
            raise Violation("one observation per data member required")
        for sample in samples:
            check(ok(), sample, {})
        if (samples[0].get("isWritablePrimary") is not True
                or any(s.get("secondary") is not True for s in samples[1:])
                or len({s.get("setVersion") for s in samples}) > 1
                or len({s.get("primary") for s in samples}) > 1):
            return None
        # Fixed by the initiating configuration. Never derive a target
        # address from the values returned by the servers.
        return {name: n for n, name in enumerate(await_commit.ROLES)}

    def control(self, gate):
        key = gate.via, gate.point
        if self.roles is None or (key in self.enabled) == (gate.action == "enable"):
            raise ValueError("out-of-order awaitData control")
        fixture = gate.command(self.enabled[key] if gate.action == "wait" else None)
        port = self.ports[self.roles[gate.via]]
        with wire.connect(port) as channel:
            channel.settimeout(35)
            if gate.action == "enable":
                # Even if reading the count fails, attempt to turn it off.
                self.enabled[key] = None
            answer = wire.observe(channel, 1, Step((), fixture.request, fixture.expect), {})
            check(fixture.expect, answer, {}, "awaitData prerequisite")
            if gate.action == "enable":
                self.enabled[key] = answer["count"]
            elif gate.action == "disable":
                del self.enabled[key]

    def select(self, step, env):
        if step.before:
            if not self.allowed or not same_pattern(step, self.allowed[0]):
                raise ValueError("unrecognized awaitData control step")
            self.allowed.pop(0)
            if step.start_before:
                self.releasing = time.monotonic_ns()
            for gate in step.before:
                self.control(gate)
            if "await.behind" in step.rules:
                self.started = time.monotonic_ns()
        return super().select(step, env)

    def completion(self):
        if self.enabled or self.allowed:
            raise Violation("incomplete awaitData prerequisites")
        return await_commit.observation(self.started, self.releasing, time.monotonic_ns())

    def close(self):
        try:
            for role, point in list(self.enabled):
                try:
                    self.control(await_commit.Gate(role, point, "disable"))
                except (OSError, ValueError, Violation, RuntimeError):
                    pass
        finally:
            super().close()


class TimeoutGroup(Group):
    controlled_members = (0, 1, 2)
    program = staticmethod(deadlines.history)
    control = deadlines.Operation

    def __init__(self, target, binary, data):
        if target != "mongodb":
            raise ValueError("write concern timeouts require a private MongoDB group")
        super().__init__(target, binary, data)
        self.paused = set()
        self.shortened = set()
        self.allowed = tuple(s for s in self.program().steps if type(s) is self.control and s.before)

    def fixture(self, item):
        if self.roles is None or item.via not in ("left", "right"):
            raise ValueError("expected an elected secondary for replication control")
        port = self.ports[self.roles[item.via]]
        with wire.connect(port) as connection:
            connection.settimeout(35)
            setting = item.request["mode"] == "alwaysOn"
            state = self.paused if item.request["configureFailPoint"] == deadlines.STOP else self.shortened
            if setting:
                state.add(item.via)
            reply = wire.observe(connection, 1, Step((), item.request, item.expect), {})
            check(item.expect, reply, {}, "replication fixture")
            if item.increment:
                wait = item.wait_after(reply["count"])
                signal = wire.observe(connection, 2, Step((), wait.request, wait.expect), {})
                check(wait.expect, signal, {}, "new replication pause")
            elif not setting:
                state.remove(item.via)

    def select(self, step, env):
        if type(step) is self.control and step.before:
            if not any(same_pattern(step, allowed) for allowed in self.allowed):
                raise ValueError("unrecognized write concern controls")
            for item in step.before:
                self.fixture(item)
        if self.config_server and step.via == "router":
            return config_router(self)
        return super().select(step, env)

    def close(self):
        try:
            for item in (*deadlines.controls(False), *deadlines.polling(False)):
                state = self.paused if item.request["configureFailPoint"] == deadlines.STOP else self.shortened
                if item.via in state:
                    try:
                        self.fixture(item)
                    except (OSError, Violation, RuntimeError):
                        # A failed observation cannot leave an owned
                        # process running with replication disabled.
                        pass
        finally:
            super().close()


def config_router(group):
    if not group.config_server or group.roles is None:
        raise ValueError("router requires an initialized config replica set")
    if group.router is None:
        i = group.roles["primary"]
        seed = targets.Endpoint(group.nodes[i], group.ports[i])
        manager = targets.mongos(group.binary.with_name("mongos"), group.data, seed)
        group.router = group.stack.enter_context(manager)
    return group.router


class SessionGroup(Group):
    config_server = True

    def __init__(self, target, binary, data):
        super().__init__(target, binary, data)
        self.router = None
        self.stack = ExitStack()

    def select(self, step, env):
        if step.via != "router":
            return super().select(step, env)
        if self.router is None:
            if self.roles is None:
                raise ValueError("session router requires a primary")
            import balance_proxy
            i = self.roles["primary"]
            seed = targets.Endpoint(self.nodes[i], self.ports[i])
            proxy = targets.available_port()
            child = targets.mongos(self.binary.with_name("mongos"), self.data, seed, controls=True, proxy=proxy)
            self.router = self.stack.enter_context(child)
            self.balanced = self.stack.enter_context(balance_proxy.listener((proxy,)))
        return self.router

    def session_port(self, plan):
        if self.router is None or not session_preference.routed(plan) or not session_preference.registered(plan):
            raise ValueError("uninitialized or invalid session router selection")
        return self.balanced if session_preference.balanced(plan) else self.router

    def close(self):
        try:
            self.stack.close()
        finally:
            super().close()


class RoutedLagGroup(TimeoutGroup):
    config_server = True
    controlled_members = ()
    program = staticmethod(routed_isolation.history)
    control = routed_isolation.Controlled

    def __init__(self, target, binary, data):
        super().__init__(target, binary, data)
        self.router = None
        self.stack = ExitStack()

    def close(self):
        try:
            self.stack.close()
        finally:
            super().close()


class RecoveryGroup(Group):
    config_server = True

    def __init__(self, target, binary, data, *, refinement=False):
        if target != "mongodb":
            raise ValueError("resharding recovery requires a private MongoDB group")
        super().__init__(target, binary, data)
        self.router = None
        self.stack = ExitStack()
        self.armed = set()
        self.schedule = ddl_backup if refinement else recovery
        self.allowed = tuple(s for s in self.schedule.history().steps if type(s) is recovery.Controlled)

    def fixture(self, item):
        if self.roles is None or item.via != "primary":
            raise ValueError("unknown initial primary in the resharding control")
        index = self.roles[item.via]
        request = item.request
        name = request.get("configureFailPoint")
        setting = name and request["mode"] == "alwaysOn"
        if setting:
            self.armed.add(name)
        with wire.connect(self.ports[index]) as connection:
            connection.settimeout(50)
            command = Step((), request, item.expect)
            result = wire.observe(connection, 1, command, self.bindings())
            check(item.expect, result, {}, "resharding fixture " + command.command)
        if name and not setting:
            self.armed.remove(name)

    def select(self, step, env):
        if type(step) is recovery.Controlled:
            if not any(same_pattern(step, allowed) for allowed in self.allowed):
                raise ValueError("unknown resharding control sequence")
            for item in step.before:
                self.fixture(item)
        if step.via != "router":
            if "recover.elect" in step.rules:
                self.exclusions[step.via] = time.monotonic() + step.request[step.command]
            return super().select(step, env)
        return config_router(self)

    def close(self):
        try:
            # Disarm the original primary even when a failed observation
            # prevents the planned release. All processes are disposable.
            for name in sorted(self.armed):
                try:
                    self.fixture(self.schedule.configure(name, False))
                except (OSError, Violation, RuntimeError):
                    # A failed history never earns a release verdict.
                    pass
        finally:
            try:
                self.stack.close()
            finally:
                super().close()


class InitialSyncGroup(Group):
    controlled_members = (2,)

    def __init__(self, target, binary, data):
        if target != "mongodb":
            raise ValueError("initial sync requires a private MongoDB group")
        super().__init__(target, binary, data)

    def assignment(self, samples):
        if len(samples) != self.size:
            raise Violation("one observation per initial sync process required")
        for response in samples:
            check(ok(), response, {})
        # The idle third node has no membership until the reconfiguration.
        a, b, c = samples
        if c.get("setName") is not None or c.get("secondary") or c.get("isWritablePrimary"):
            raise Violation("initial sync recipient already joined")
        if (a.get("isWritablePrimary") is True and b.get("secondary") is True
                and "primary" in a and a["primary"] == b.get("primary")):
            return {role: i for i, role in enumerate(voters.ROLES)}
        return None

    def transition(self, step):
        if (self.roles is None or type(step) is not initial_sync.Controlled
                or not any(same_pattern(step, item) for item in initial_sync.history().steps)):
            raise ValueError("unexpected initial sync control")
        for index, control in enumerate(step.before, 1):
            if control.via != "right" or self.roles[control.via] != 2:
                raise ValueError("initial sync requires the isolated third member")
            with wire.connect(self.ports[2]) as connection:
                connection.settimeout(35)
                command = Step((), control.request, control.expect)
                value = wire.observe(connection, index, command, self.bindings())
                check(control.expect, value, {}, "initial sync fixture " + command.command)


class DiscoveryGroup(Group):
    size = len(member_discovery.ROLES)

    def __init__(self, target, binary, data):
        if target != "mongodb":
            raise ValueError("member discovery requires a private MongoDB group")
        super().__init__(target, binary, data)

    def bindings(self):
        return member_discovery.bindings(self.addresses)

    def assignment(self, samples):
        # Wait for initial sync and agreement only. Neither member lists
        # nor observed addresses can choose the expected roles or values.
        if len(samples) != self.size:
            raise Violation("one observation per member required")
        for response in samples:
            check(ok(), response, {})
        if len({r.get("setVersion") for r in samples}) != 1 or "setVersion" not in samples[0]:
            return None
        if len({r.get("primary") for r in samples}) != 1 or "primary" not in samples[0]:
            return None
        # An election can advertise its winner while that member is
        # still draining as a secondary. Wait for an actual writer.
        if sum(r.get("isWritablePrimary") is True for r in samples) != 1:
            return None
        if not all(r.get("secondary") or r.get("isWritablePrimary") or r.get("arbiterOnly") for r in samples):
            return None
        return {name: i for i, name in enumerate(member_discovery.ROLES)}
