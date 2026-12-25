"""DNS TXT defaults, overrides and parser errors at the C release test hook."""

from .client import ClientHistory
from .terms import Diagnostic, Elements, Kind, MessageWording, OneOf, TextIncludes
from .uri_parser import PROFILE, call, getter
from .uri_prose import PASSWORD


SUITE = "dns-txt"
PRECEDENCE = "txt_precedence"
DEFAULT = "txt_default"
REJECT = "txt_reject"
URI = "mongodb+srv://cluster.example.test/"


def program(name, rule, uri, *steps):
    begin = call("uri_new_with_error", rule, inputs={"uri": uri}, hasError=False, warned=False)
    end = call("uri_destroy", rule)
    return ClientHistory("dns_txt_" + name, (begin, *steps, end), profile=PROFILE)


def observe(rule, record, key, value, *, error=None, warning=None, trace=None):
    # The private C fixture applies a record immediately before the public
    # getter. Its outcome is checked independently of the getter result.
    req = {"txtRecord": record}
    if key == "option_as_bool":
        req.update(option="loadBalanced", fallback=not value)
    clean = {"level": Kind.NONEMPTY, "text": Diagnostic((PASSWORD,))}

    def output(enabled):
        result = {"applied": error is None, "tracing": enabled}
        if error is not None:
            result.update(invalidArgument=True, message=MessageWording(error, PASSWORD))
        fragment = warning or (trace if enabled else None)
        if fragment:
            wanted = {"level": "warning" if warning else "trace", "text": TextIncludes((fragment,))}
            result["logs"] = Elements(clean, 1, some=wanted)
        else:
            result["logs"] = Elements({"level": "trace", "text": clean["text"]}) if enabled else []
        return result

    return call("uri_get_" + key, rule, inputs=req, value=value, txt=OneOf((output(False), output(True))))


def precedence():
    rule = PRECEDENCE
    source = "authSource=" + PASSWORD
    return program("precedence", rule, "mongodb://localhost/?replicaSet=original",
                   observe(rule, "replicaSet=" + PASSWORD, "replica_set", "original",
                           warning='Ignoring URI option "replicaset"'),
                   call("uri_set_auth_source", rule, inputs={"value": "original"}),
                   observe(rule, source, "auth_source", "original", trace='Cannot override URI option "authsource"'),
                   observe(rule, source, "auth_source", "original", trace='Ignoring URI option "authsource"'),
                   getter("replica_set", rule, "original"))


def histories():
    cases = [precedence(),
             program("combined", DEFAULT, URI,
                     observe(DEFAULT, "replicaSet=rs0&authSource=external%44b", "replica_set", "rs0"),
                     getter("auth_source", DEFAULT, "externalDb")),
             program("load_balanced", DEFAULT, URI, observe(DEFAULT, "loadBalanced=true", "option_as_bool", True)),
             program("override", PRECEDENCE, URI + "?loadBalanced=false",
                     observe(PRECEDENCE, "loadBalanced=true", "option_as_bool", False,
                             warning='Ignoring URI option "loadbalanced"')),
             program("source", PRECEDENCE, URI + "?authSource=private",
                     observe(PRECEDENCE, "authSource=" + PASSWORD, "auth_source", "private",
                             trace='Ignoring URI option "authsource"'))]
    errors = [(PASSWORD + "=value", 0, "prohibited"),
              (PASSWORD, 0, 'contains no "="'),
              ("replicaSet=" + PASSWORD + "%zz", 0, "is invalid"),
              ("authSource=é&replicaSet=" + PASSWORD + "%zz", 13, "is invalid"),
              ("ssl=false", 0, "prohibited"), ("tls=false", 0, "prohibited"),
              ("srvMaxHosts=2", 0, "prohibited"), ("srvServiceName=other", 0, "prohibited"),
              ("srvAllowedHostsSuffix=example.test", 0, "prohibited"),
              ("authSource=%C3%A9&other=x", 18, "prohibited")]
    for i, (text, offset, reason) in enumerate(errors):
        want = "TXT record position " + str(offset) + " " + reason
        cases.append(program("invalid_" + str(i), REJECT, URI + "?replicaSet=original",
                             observe(REJECT, text, "replica_set", "original", error=want)))
    return cases
