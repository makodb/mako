"""API v1 instability recorded by the pinned 8.0 command declarations."""

import release_idl


def inventory(rows):
    """Map each unstable path to the first unstable field on its request path."""
    types = {r["symbol"]: r for r in rows if "command" not in r}
    results = {}
    for row in rows:
        if "command" not in row or row.get("apiVersion") != "1":
            continue
        command = row["command"]
        fields = [(p, f) for p, f in release_idl.declarations(row, types) if f.get("stability") == "unstable"]
        for path, field in fields:
            if (command, path) in results:
                raise ValueError(f"ambiguous unstable field {command}.{path}")
            parents = [p for p, _ in fields if path.startswith((p + ".", p + "[]."))]
            results[command, path] = {"root": min(parents, key=len, default=path),
                                      "source": field["source"], "line": field["line"],
                                      "ignored": field.get("ignore", False)}
    if any(f.get("stability") == "unstable" for _, f in release_idl.field_paths(types["GenericArguments"], types)):
        raise ValueError("unreviewed unstable generic argument")
    return results


def roots(paths, commands):
    return {(cmd, path) for (cmd, path), item in paths.items() if cmd in commands and path == item["root"]}
