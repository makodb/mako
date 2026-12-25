"""Run the four OP_COMPRESSED URI examples and a two-codec control."""

from dataclasses import replace

from . import bulk_counts, client_compression, stable_client, wire_compression
from .client import ClientHistory, ComparedCall
from .terms import Contains, Elements, ok, require

SUITE = "compression-ping"
ONE = "ping-snappy"
BOTH = "ping-both"
ENABLED = {ONE: ("snappy",), BOTH: ("snappy", "zlib")}
OFFERS = ("snappy", "snoopy", "snappy,zlib", "zlib,snappy")
RULE = "client.codec_ping"
EXAMPLE = "client.codec_ping_example"


def arguments(profile):
    return ["--networkMessageCompressors", ",".join(ENABLED[profile]), "-vvv"]


def prediction(step, offer, names, common, selected):
    greeting = client_compression.trace(names, False)["handshakes"].member
    response = Contains({"compression": list(common)}) if common else Contains({}, ("compression",))
    physical = {"name": "ping", "codec": wire_compression.IDS.get(selected)}
    log = Elements(selected, minimum=1) if selected else []
    transport = {"handshakes": [greeting], "server": response, "requests": [physical], "decompressed": log}
    return replace(step.expect, fields={**step.expect.fields, "transport": transport,
                                        "unsupportedCompressor": offer == "snoopy"})


def program(profile, offer):
    require(profile in ENABLED and offer in OFFERS, "known compressor example")
    require(profile == ONE or offer == OFFERS[-1], "only the disputed order needs the control")
    names = [v for v in offer.split(",") if v in wire_compression.IDS]
    common = wire_compression.negotiate(names, ENABLED[profile])
    step = stable_client.annotate(bulk_counts.command(RULE, "admin", {"ping": 1}, ok()), None)
    req = {**step.request, "compressorOffer": offer}
    expect = prediction(step, offer, names, common, common[0] if common else None)
    check = replace(step, request=req, expect=expect)
    if profile == ONE and offer == OFFERS[-1]:
        check = ComparedCall.alongside(check, EXAMPLE, prediction(step, offer, names, common, "zlib"))
    name = "driver-" + profile + "-" + offer.replace(",", "-")
    return ClientHistory(name, (check,), profile)


def histories():
    return [*(program(ONE, offer) for offer in OFFERS), program(BOTH, OFFERS[-1])]
