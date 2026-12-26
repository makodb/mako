"""Mechanism property validation by the unconnected URI constructor only."""

from .uri_parser import getter
from .uri_prose import constructor
from .uri_settings import destroy, program


OIDC = "MONGODB-OIDC"
KERBEROS = "GSSAPI"
RESOURCE = "https://resource.example.test/"
ENVIRONMENTS = ("test", "azure", "gcp", "k8s")


def query(name, rule, mechanism, properties, *, user=False, error=None, mixed=False):
    principal = "reader" if user else None
    prefix = "reader@" if user else ""
    uri = f"mongodb://{prefix}host.example.test/?authMechanism={mechanism}"
    if properties:
        tokens = [f"{key.lower() if mixed else key}:{value}" for key, value in properties.items()]
        uri += "&authMechanismProperties=" + ",".join(tokens)
    start = constructor("uri_new_with_error", rule, uri, error=error)
    if error is not None:
        return program(name, start)
    expected = {key.lower(): value for key, value in properties.items()}
    if mechanism == KERBEROS:
        expected.setdefault("service_name", "mongodb")
    return program(name, start, getter("auth_mechanism", rule, mechanism),
                   getter("auth_source", rule, "$external"), getter("username", rule, principal),
                   getter("mechanism_properties", rule, expected), destroy())


def environments():
    for lower in (False, True):
        style = "lower" if lower else "upper"
        for env in ENVIRONMENTS:
            for user in (False, True):
                for resource in (False, True):
                    option = {"ENVIRONMENT": env}
                    if resource:
                        option["TOKEN_RESOURCE"] = RESOURCE
                    error = None
                    if user and env != "azure":
                        error = "'MONGODB-OIDC' authentication environment does not accept a username"
                    elif resource and env not in ("azure", "gcp"):
                        error = "'MONGODB-OIDC' authentication environment does not accept TOKEN_RESOURCE"
                    elif not resource and env in ("azure", "gcp"):
                        error = "'MONGODB-OIDC' authentication environment requires TOKEN_RESOURCE"
                    name = f"oidc_{style}_{env}_{int(user)}_{int(resource)}"
                    yield query(name, "oidc_matrix", OIDC, option, user=user, error=error, mixed=lower)
        for value in ("AZURE", "other"):
            error = "'MONGODB-OIDC' authentication has unrecognized ENVIRONMENT property"
            yield query("oidc_" + style + "_" + value, "oidc_unknown", OIDC,
                        {"ENVIRONMENT": value}, error=error, mixed=lower)
        # The driver specification requires an error with no matching
        # provider. A successful parse makes no claim about later stages.
        yield query("oidc_resource_" + style, "oidc_deferred", OIDC, {"TOKEN_RESOURCE": RESOURCE}, mixed=lower)


def kerberos():
    yield query("gssapi_default", "gssapi_name", KERBEROS, {}, user=True)
    for lower in (False, True):
        style = "lower" if lower else "upper"
        props = {"SERVICE_NAME": "custom", "SERVICE_REALM": "EXAMPLE.TEST", "SERVICE_HOST": "host.example.test"}
        yield query("gssapi_service_" + style, "gssapi_name", KERBEROS, props, user=True, mixed=lower)
        for value in ("true", "false", "none", "forward", "forwardAndReverse", "other"):
            invalid = value not in ("true", "false")
            reason = ("'GSSAPI' authentication mechanism requires CANONICALIZE_HOST_NAME "
                      'is either "true" or "false"') if invalid else None
            yield query("gssapi_" + style + "_" + value, "gssapi_mode", KERBEROS,
                        {"CANONICALIZE_HOST_NAME": value}, user=True, error=reason, mixed=lower)


def sources():
    from .handshake_mechanisms import SOURCES

    for case in SOURCES:
        uri = "mongodb://host.example.test/" + case.database
        if case.source:
            uri += "?authSource=" + case.source.replace("$", "%24")
        rule = "no_credentials"
        start = constructor("uri_new_with_error", rule, uri)
        yield program(case.name, start, getter("database", rule, case.database or None),
                      getter("auth_source", rule, case.source or case.database or "admin"),
                      getter("auth_mechanism", rule, None), getter("username", rule, None), destroy())
    for database in ("", "test"):
        uri = "mongodb://host.example.test/" + database + "?authSource="
        err = "authSource may not be specified as an empty string"
        yield program("empty_source_" + (database or "default"),
                      constructor("uri_new_with_error", "empty_source", uri, error=err))


def histories():
    return [*environments(), *kerberos(), *sources()]
