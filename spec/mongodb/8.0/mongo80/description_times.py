"""Server description clocks and RTT transitions on private C fixture inputs."""

from dataclasses import replace

from . import library
from .driver_runtime import call
from .terms import Advanced, Bind, Kind, Long, Metric, Ref, require


PREFIX = "driver-library-rtt-"
MEASURE = "client.rtt_update_time"
NEGATIVE = "client.rtt_negative"
DISCONNECT = "client.rtt_disconnect"
UNSET = -1


def rtt(name, rule, expected, **data):
    step = call("server_description_round_trip_time", rule, Long(expected), rttFixture=data)
    return library.program("rtt-" + name, step)


def invalid(previous, *, release=False):
    require(previous in (None, 10) and type(release) is bool, "new or established average")
    # The test plan says to reject invalid samples. The C helper instead
    # ignores -1 only and applies alpha 0.2 to an ordinary negative number.
    data = {} if previous is None else {"previous": previous}
    label = "first" if previous is None else "later"
    answer = (UNSET if previous is None else previous)
    if release:
        answer = -5 if previous is None else 7
    suffix = "_261" if release else ""
    return rtt(label + suffix, NEGATIVE + suffix, answer, sample=-5, **data)


def disconnect(previous, *, release=False):
    require(previous in (5, 80) and type(release) is bool, "known description before disconnect")
    suffix = "_261" if release else ""
    return rtt(f"disconnect_{previous}" + suffix, DISCONNECT + suffix,
               UNSET if release else 0, previous=previous, disconnect=True)


def clocks(name, written, delay, sample):
    start = Ref("early", Kind.COUNTER)
    lower = Ref("beforeHello", Kind.COUNTER)
    update = Ref("recorded", Kind.COUNTER)
    data = {"delayUS": delay, "sampleMS": sample}
    if written is not None:
        data["writtenMS"] = Long(written)
    step = call("server_description_last_update_time", MEASURE,
                Bind(update.name, Metric(lower)), clockFixture=data)
    fields = {"start": Bind(start.name, start.kind),
              "before": Bind(lower.name, Advanced(start, delay) if delay else Metric(start)),
              **step.expect.fields, "after": Metric(update),
              "writtenMS": Long(written if written is not None else UNSET)}
    measured = replace(step, expect=replace(step.expect, fields=fields))
    return library.program("description-time-" + name, measured)


def histories():
    for release in (False, True):
        for previous in (None, 10):
            yield invalid(previous, release=release)
        for previous in (5, 80):
            yield disconnect(previous, release=release)
    yield rtt("unchanged", "client.rtt_unset", 10, sample=UNSET, previous=10)
    yield rtt("zero", "client.rtt_zero", 0, sample=0)
    yield rtt("zero_next", "client.rtt_zero", 8, sample=0, previous=10)
    for previous in (5, 80):
        yield rtt(f"restart_{previous}", "client.rtt_reconnect", 35,
                  previous=previous, disconnect=True, sample=35)
        yield rtt(f"average_{previous}", "client.rtt_reconnect", 30,
                  previous=previous, disconnect=True, sample=35, subsequent=10)
    for label, written in (("value", 1698888777654), ("epoch", 0), ("absent", None)):
        for delay, sample in ((0, 0), (12000, 12), (12000, 70)):
            yield clocks(f"{label}_{delay}_{sample}", written, delay, sample)
