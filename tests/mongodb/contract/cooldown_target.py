"""Track each real hello around a single lost greeting, on the monitored socket."""

from contextlib import ExitStack, contextmanager
from dataclasses import replace
import socketserver
import threading
import time

from ports import available_port
from mongo80 import scan_cooldown as model
from mongo80.terms import same_pattern, Violation
import deadline_samples
import driver
import loss
import wire


class Router(socketserver.BaseRequestHandler):
    def handle(self):
        endpoint = self.server
        self.request.settimeout(14)
        try:
            with wire.connect(endpoint.port) as upstream:
                first = True
                while (message := loss.frame(self.request)) is not None:
                    verb = loss.command(message)
                    stamp = time.monotonic_ns()
                    if verb in (None, "hello", "isMaster", "ismaster"):
                        endpoint.scans.append(stamp)
                    elif first or verb not in ("ping", "endSessions"):
                        raise Violation("unexpected scanner request")
                    elif verb == "ping":
                        endpoint.pings.append(stamp)
                    upstream.sendall(message)
                    response = loss.frame(upstream)
                    if response is None:
                        raise Violation("missing local server response")
                    if endpoint.drop and first and not endpoint.lost:
                        endpoint.lost = time.monotonic_ns()
                        return
                    self.request.sendall(response)
                    first = False
        except (OSError, ValueError, Violation) as exc:
            endpoint.errors.append(str(exc))


@contextmanager
def local(port, drop):
    with socketserver.ThreadingTCPServer(("127.0.0.1", available_port()), Router) as relay:
        relay.port, relay.drop, relay.lost = port, drop, None
        relay.scans, relay.pings, relay.errors = [], [], []
        thread = threading.Thread(target=relay.serve_forever, args=(0.02,))
        thread.start()
        try:
            yield relay
        finally:
            relay.shutdown()
            thread.join()


def observe(ports, plan, adapter):
    if (not any(same_pattern(plan, p) for p in model.histories())
            or type(ports) is not tuple or len(ports) != (2 if plan.name.endswith("_pair") else 1)
            or any(type(v) is not int or not 0 < v < 65536 for v in ports) or len(set(ports)) != len(ports)):
        raise ValueError("unregistered scanner test")
    step, = plan.steps
    req = step.request
    times = req["atMS"]
    ping = {k: req[k] for k in ("api", "database", "command")}
    batch = replace(plan, steps=(replace(step, request=ping),) * len(times))
    messages = list(driver.inputs(batch))
    options = "&".join(k + "=" + str(v).lower() for k, v in req["options"].items())
    result = {k: [] for k in ("replies", "monitored", "pings", "greetings", "atUS", "otherGreetings", "peers")}
    with ExitStack() as stack:
        relays = [stack.enter_context(local(p, i == 0)) for i, p in enumerate(ports)]
        primary = relays[0]
        hosts = ",".join("127.0.0.1:" + str(r.server_address[1]) for r in relays)
        uri = "mongodb://" + hosts + "/?" + options
        with driver._live_calls(adapter, uri, batch, messages.__getitem__) as advance:
            for ms in times:
                if ms:
                    if primary.lost is None:
                        raise Violation("failed to intercept first greeting")
                    deadline = primary.lost + ms * 1000000
                    while (delay := deadline - time.monotonic_ns()) > 0:
                        time.sleep(delay / 1e9)
                result["atUS"].append((time.monotonic_ns() - primary.lost) // 1000 if ms else 0)
                before = [len(r.pings) for r in relays]
                reply = advance()
                peers = [i for i, r in enumerate(relays) for _ in range(before[i], len(r.pings))]
                result["replies"].append(reply["success"] is True and reply["reply"].get("ok") == 1)
                result["monitored"].append(sum(e["name"] == "ping" for e in reply["events"]))
                result["pings"].append(len(peers))
                result["peers"].append(peers[0] if len(peers) == 1 else None)
                result["greetings"].append(len(primary.scans))
                result["otherGreetings"].append(len(relays[1].scans) if len(relays) == 2 else 0)
    if any(r.errors for r in relays) or primary.lost is None:
        raise Violation("scanner relay did not finish cleanly")
    result["reconnectUS"] = (primary.scans[1] - primary.lost) // 1000 if len(primary.scans) > 1 else None
    return result


def validate(step, sample, compared):
    n = len(step.request["atMS"])
    counts = ("pings", "monitored", "greetings", "otherGreetings", "atUS")
    traces = {*counts, "replies", "peers"}
    if (type(sample) is not dict or set(sample) != traces | {"reconnectUS"}
            or any(type(sample[k]) is not list or len(sample[k]) != n for k in traces)
            or any(type(x) is not int or x < 0 for k in counts for x in sample[k])
            or any(type(v) is not bool for v in sample["replies"])
            or any(v is not None and (type(v) is not int or v not in (0, 1)) for v in sample["peers"])
            or any((p is None) != (count != 1) for p, count in zip(sample["peers"], sample["pings"]))
            or any(sorted(sample[k]) != sample[k] for k in ("atUS", "greetings", "otherGreetings"))
            or (sample["reconnectUS"] is None) != (sample["greetings"][-1] < 2)
            or sample["reconnectUS"] is not None and (type(sample["reconnectUS"]) is not int
                                                       or sample["reconnectUS"] < 0)):
        raise ValueError("invalid scanner observation")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete scanner run")
    return result
