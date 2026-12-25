"""Handshake environment metadata and the following explicit hello."""

from dataclasses import dataclass

from .client import Call, ClientHistory, ComparedCall
from .client_batches import GREETING
from .client_metadata import metadata
from .terms import Contains, Distance, OneOf, ok, require


SUITE = "handshake-env"
PREFIX = "handshake_environment_"
AWS = "AWS_EXECUTION_ENV"
MEMORY = "AWS_LAMBDA_FUNCTION_MEMORY_SIZE"
RUNTIME = "AWS_LAMBDA_RUNTIME_API"
KUBE = "KUBERNETES_SERVICE_HOST"
PROVIDER = "client.handshake_provider"
FALLBACK = "client.handshake_conflict"
LIMIT = "client.handshake_limit"
CONTAINER = "client.handshake_container"
GCP = "client.handshake_function_name"
RULES = {PROVIDER, FALLBACK, LIMIT, CONTAINER, GCP}


@dataclass(frozen=True)
class Program(ClientHistory):
    variables: tuple = ()


def faas(env):
    aws = bool(env.get(RUNTIME)) or env.get(AWS, "").startswith("AWS_Lambda_")
    vercel = bool(env.get("VERCEL"))
    azure = bool(env.get("FUNCTIONS_WORKER_RUNTIME"))
    gcp = bool(env.get("K_SERVICE") or env.get("FUNCTION_NAME"))
    if sum((aws or vercel, azure, gcp)) != 1:
        return {}
    if azure:
        return {"name": "azure.func"}
    if vercel:
        result = {"name": "vercel"}
        region = "VERCEL_REGION"
        numbers = {}
    elif aws:
        result = {"name": "aws.lambda"}
        region = "AWS_REGION"
        numbers = {MEMORY: "memory_mb"}
    else:
        result = {"name": "gcp.func"}
        region = "FUNCTION_REGION"
        numbers = {"FUNCTION_MEMORY_MB": "memory_mb", "FUNCTION_TIMEOUT_SEC": "timeout_sec"}
    if env.get(region):
        result["region"] = env[region]
    for key, field in numbers.items():
        value = env.get(key, "")
        if value.isascii() and value.isdecimal() and int(value) < 2**31:
            result[field] = int(value)
    return result


def environment(env, docker):
    values = faas(env)
    container = {"runtime": "docker"} if docker else {}
    if env.get(KUBE):
        container["orchestrator"] = "kubernetes"
    if container:
        values["container"] = container
    if len(values.get("region", "").encode()) >= 512:
        # The region alone cannot fit. The first reduction retains
        # the provider name and removes optional environment fields.
        values = {"name": values["name"]}
    return {"docker": docker, **({"env": values} if values else {})}


def program(name, rule, env):
    require(rule in RULES and all(type(k) is str and type(v) is str for k, v in env.items()),
            "registered environment variables")
    def greeting(values):
        expected = OneOf(tuple(environment(values, docker) for docker in (False, True)))
        return Contains({**GREETING.fields, "client": metadata((), None), "clientBytes": Distance(5, 512),
                         "environment": expected})

    command = {"hello": 1}
    started = {"name": "hello", "database": "admin", "command": Contains(command, ("client",))}
    request = {"api": "mongoc_database_command_simple", "database": "admin", "command": command}
    result = Contains({"events": [started], "success": True, "reply": ok(isWritablePrimary=True),
                       "initialHandshake": [greeting(env)]}, ("error",))
    step = Call(("client.monitor", rule), "hello", request, result)
    if rule == GCP:
        release = {k: v for k, v in env.items() if k != "FUNCTION_NAME"}
        step = ComparedCall.alongside(step, "client.handshake_gcp_release",
                                      Contains({**result.fields, "initialHandshake": [greeting(release)]}, result.absent))
    return Program(PREFIX + name, (step,), variables=tuple(env.items()))


def histories():
    aws = {AWS: "AWS_Lambda_java8", "AWS_REGION": "us-east-2", MEMORY: "1024"}
    azure = {"FUNCTIONS_WORKER_RUNTIME": "node"}
    gcp = {"K_SERVICE": "servicename", "FUNCTION_MEMORY_MB": "1024",
           "FUNCTION_TIMEOUT_SEC": "60", "FUNCTION_REGION": "us-central1"}
    vercel = {"VERCEL": "1", "VERCEL_REGION": "cdg1"}
    return [program(str(n), rule, env) for n, (rule, env) in enumerate((
        (PROVIDER, aws), (PROVIDER, azure), (PROVIDER, gcp), (PROVIDER, vercel),
        (FALLBACK, {AWS: aws[AWS], **azure}), (LIMIT, {AWS: aws[AWS], "AWS_REGION": "a" * 512}),
        (FALLBACK, {AWS: aws[AWS], MEMORY: "big"}), (FALLBACK, {AWS: "EC2"}),
        (CONTAINER, {**aws, KUBE: "1"}),
    ), 1)] + [
        program("runtime", PROVIDER, {RUNTIME: "1", "AWS_REGION": "us-east-2"}),
        program("priority", PROVIDER, {**aws, **vercel}),
        program("multiple", FALLBACK, {**gcp, **vercel, KUBE: "1"}),
        program("container", CONTAINER, {KUBE: "1"}),
        program("function", GCP, {"FUNCTION_NAME": "name", "FUNCTION_REGION": "us-central1"}),
    ]
