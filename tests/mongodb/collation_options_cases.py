"""Full collation validation replies, defaults and cross-field restrictions."""

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline
from read_collation_cases import options

DB = "collation_options"


def cases():
    specs = [*options]
    specs.extend({**value, "locale": "en"} for value in options
                 if isinstance(value, dict) and value.get("locale") == "simple")
    specs.extend({"locale": locale} for locale in (
        "fr_CA", "fr-CA", "en_GB", "en-us", "EN", "es@collation=traditional",
        "de@collation=phonebook", "en@collation=standard", "fr@foo=x", "notValid",
        "zh_Hant", "sv", "root", "en\0", "da", "th", "af", "fa", "zh", "ja",
    ))
    for locale in ("simple", "en", "fr_CA"):
        for strength in range(1, 6):
            for option in [
                {"backwards": True}, {"backwards": False}, {"caseFirst": "upper"},
                {"caseFirst": "lower", "caseLevel": True}, {"version": "57.1"},
                {"version": "74.2", "caseFirst": "upper"}, {"maxVariable": "space"},
            ]:
                specs.append(dict(locale=locale, strength=strength, **option))
    for i, option in enumerate(specs):
        for name in ["c", "absent"]:
            for command in [
                {"find": name, "collation": option},
                aggregate([], 0, name, collation=option),
            ]:
                yield f"{next(iter(command))}-{name}-{i}", command, []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        return capture_pipeline(address, client, DB, [{"create": "c"}], cases())
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def collation_options_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
