"""Local SRV validation before a resolver or transport is selected."""

from itertools import groupby

from .client import ClientHistory
from .terms import TextIncludes, require
from .uri_parser import PROFILE, call, getter


SUITE = "dns-srv"
DOMAIN = "srv_domain"
SUFFIX = "srv_suffix"
REJECT = "srv_suffix_invalid"
COPY = "srv_suffix_copy"
RESERVED = ("test", "localhost", "invalid", "example", "local", "internal", "corp", "home", "mail")
REASONS = {"INVALID": "must be subdomain", "INVALID_NAME": "is not a well-formed domain name",
           "INVALID_SUFFIX": "must end with srvallowedhostssuffix", "INVALID_LEVELS": "at least one more domain level"}


def labels(name):
    """Case fold ASCII and encode the selected internationalized labels."""
    pieces = name.removesuffix(".").split(".")
    if not all(pieces):
        return ()
    return tuple((s if s.isascii() else "xn--" + s.encode("punycode").decode("ascii")).lower() for s in pieces)


def decision(service, target, suffix=None):
    host = labels(target)
    # The normalized target grammar applies to both validation modes.
    # The configured suffix itself has its own normalization rules.
    if not host or any(not c.isascii() or not (c.isalnum() or c in "-_") for label in host for c in label):
        return "INVALID_NAME"
    if suffix is not None:
        domain = labels(suffix.strip("."))
        require(domain and (len(domain) > 1 or domain[0] in RESERVED), "valid suffix option")
        return "VALID" if len(host) > len(domain) and host[-len(domain):] == domain else "INVALID_SUFFIX"
    srv = labels(service)
    require(srv, "service labels")
    if len(srv) < 3 and host == srv:
        return "INVALID_LEVELS"
    domain = srv[1:] if len(srv) >= 3 else srv
    return "VALID" if len(host) > len(domain) and host[-len(domain):] == domain else "INVALID"


def program(name, uri, targets, *, copy=False):
    # Only the literal SRV service and single-option forms in the tables.
    require(uri.startswith("mongodb+srv://") and "%" not in uri and "&" not in uri, "literal SRV input")
    prefix, _, query = uri.removeprefix("mongodb+srv://").partition("?")
    service = prefix.removesuffix("/")
    key, _, option = query.partition("=")
    require(key.lower() in ("", "tls", "srvallowedhostssuffix"), "review SRV option")
    suffix = option if key.lower() == "srvallowedhostssuffix" else None
    rule = COPY if copy else SUFFIX if suffix is not None else DOMAIN
    steps = [call("uri_new_with_error", rule, inputs={"uri": uri}, hasError=False, warned=False),
             getter("hosts", rule, [])]
    read = []
    for target, published in targets:
        outcome = decision(service, target, suffix)
        require(published is None or published == outcome, "C fixture disagrees with label comparison")
        validation = {"accepted": outcome == "VALID"}
        if outcome != "VALID":
            reason = REASONS[outcome]
            if outcome == "INVALID_SUFFIX":
                reason += ' ".' + ".".join(labels(suffix.strip("."))) + '"'
            validation.update(nameResolution=True, message=TextIncludes((reason,)))
        read.append(call("uri_get_srv_hostname", rule, inputs={"srvAnswer": target},
                         value=service, validation=validation))
    steps.extend(read)
    if copy:
        steps.extend([call("uri_copy", rule), call("uri_destroy", rule), *read])
    steps.append(call("uri_destroy", rule))
    return ClientHistory("dns_srv_" + name, tuple(steps), profile=PROFILE)


def hosts(name, service, suffix, *targets, copy=False):
    uri = "mongodb+srv://" + service + "/?srvAllowedHostsSuffix=" + suffix
    return program(name, uri, [(target, None) for target in targets], copy=copy)


def oidc_inputs():
    """Parse only. The public example must fail before a resolver or client is involved."""
    from .oidc_human import HOSTS, SRV
    for name, base in (("srv", SRV), ("direct", "mongodb://localhost/?authMechanism=MONGODB-OIDC")):
        rule = "oidc_control"
        steps = (call("uri_new_with_error", rule, inputs={"uri": base}, hasError=False, warned=False),
                 getter("auth_mechanism", rule, "MONGODB-OIDC"), getter("auth_source", rule, "$external"),
                 call("uri_destroy", rule))
        yield ClientHistory("dns_oidc_control_" + name, steps, profile=PROFILE)
        step = call("uri_new_with_error", "oidc_hosts", inputs={"uri": base + HOSTS, "inspectDiagnostics": True},
                    success=False, invalidArgument=True, hasError=True,
                    message=TextIncludes(("Unsupported", "MONGODB-OIDC", "authentication mechanism property")))
        yield ClientHistory("dns_oidc_reject_" + name, (step,), profile=PROFILE)


def histories(rows):
    result = []
    for line, group in groupby(rows, key=lambda r: r["first"]):
        group = list(group)
        uri, = {r["uri"] for r in group}
        result.append(program("line_" + str(line), uri, [(r["target"], r["assertion"]) for r in group]))
    result.append(hosts("mixed", "blogs.mongodb.com", ".mongodb.com", "CLUSTER.MONGODB.COM."))
    result.append(hosts("copy", "c.d.com", "mydomain.net", "a.mydomain.net", "a.other.net", copy=True))
    for suffix in RESERVED:
        result.append(hosts(suffix, "cluster." + suffix, suffix, "db.cluster." + suffix, suffix))
    for i, value in enumerate(("MyDomain.NET.", ".mydomain.net", "...mydomain.net...")):
        result.append(hosts("option_" + str(i), "c.d.com", value, "host.mydomain.net"))
    for i, (scheme, suffix, phrase) in enumerate([
            *(("mongodb+srv", s, "must not be empty") for s in ("", ".", "..")),
            *(("mongodb+srv", s, "must contain at least two") for s in ("net", "com")),
            ("mongodb", "mydomain.net", "must not be specified with a non-SRV URI")]):
        uri = scheme + "://c.d.com/?srvAllowedHostsSuffix=" + suffix
        step = call("uri_new_with_error", REJECT, inputs={"uri": uri, "inspectDiagnostics": True},
                    success=False, invalidArgument=True, hasError=True, message=TextIncludes((phrase,)))
        result.append(ClientHistory("dns_srv_reject_" + str(i), (step,), profile=PROFILE))
    from . import dns_service
    return [*result, *oidc_inputs(), *dns_service.histories()]
