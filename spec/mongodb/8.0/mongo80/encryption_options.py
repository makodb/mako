"""Public 2.6.1 option lifetimes independent of an encryption-capable server."""

from .driver_runtime import call
from .library import program
from .terms import require


ENCRYPT = "client_encryption_encrypt_"
CONNECT = "kms_connect_callback_"
OPTIONS = "client.library_string"
ALIASES = "client.library_text"
CALLBACK = "client.library_connect"
SHAPES = (("prefix",), ("suffix",), ("prefix", "suffix"), ("substring",))


def string_steps(family, shape, *, case_sensitive, diacritic_sensitive):
    require(family in ("string", "text") and shape in SHAPES, "supported string option group")
    require(type(case_sensitive) is bool and type(diacritic_sensitive) is bool, "two sensitivity flags")
    rule = ALIASES if family == "text" else OPTIONS

    def option(method, target=None, **args):
        item = (target + "_") if target else ""
        api = ENCRYPT + family + "_" + item + "opts_" + method
        return call(api, rule, True if method == "new" else None, **args)

    yield call(ENCRYPT + "opts_new", rule, True)
    yield option("new")
    yield option("set_case_sensitive", enabled=case_sensitive)
    yield option("set_diacritic_sensitive", enabled=diacritic_sensitive)
    for mode in shape:
        yield option("new", mode)
        if mode == "substring":
            yield option("set_str_max_length", mode, length=32)
        yield option("set_str_min_query_length", mode, length=2)
        yield option("set_str_max_query_length", mode, length=8)
        yield option("set_" + mode)
        yield option("destroy", mode)
    yield call(ENCRYPT + "opts_set_" + family + "_opts", rule)
    yield option("destroy")
    yield call(ENCRYPT + "opts_destroy", rule)


def connections(attach):
    make = "new_with_user_data" if attach else "new"
    yield call(CONNECT + make, CALLBACK, True)
    yield call(CONNECT + "get_fn", CALLBACK, True)
    yield call(CONNECT + "get_user_data", CALLBACK, "first" if attach else "none")
    for token in ("second", "none"):
        yield call(CONNECT + "set_user_data", CALLBACK, token=token)
        yield call(CONNECT + "get_user_data", CALLBACK, token)
        yield call(CONNECT + "get_fn", CALLBACK, True)
    yield call(CONNECT + "destroy", CALLBACK)


def histories():
    for family in ("string", "text"):
        for i, shape in enumerate(SHAPES):
            steps = string_steps(family, shape, case_sensitive=bool(i & 1), diacritic_sensitive=bool(i & 2))
            yield program(family + "-" + "-".join(shape), *steps)
    for attach in (False, True):
        yield program("connect-" + ("data" if attach else "empty"), *connections(attach))
