"""Finite, in-memory specification of fill and densification stages."""

from . import series
from .date_math import MONTHS, WIDTH, shift
from .expressions import ExpressionFailure, MISSING, value
from .query import fields, simple
from .terms import CarryRows, Decimal128, Millis, require


def partition_fields(options):
    keys = options.get("partitionByFields", [])
    require(type(keys) is list, "list of field names")
    for key in keys:
        if type(key) is not str or key.startswith("$"):
            raise ExpressionFailure("gaps.partition_key")
        simple(key)
    require(len(keys) == len(set(keys)), "distinct group keys")
    return keys


def partitions(rows, keys, options, rules, scope):
    groups = {}
    for row in rows:
        if "partitionBy" in options:
            group = (value(options["partitionBy"], row, rules, scope),)
        else:
            group = tuple(row.get(k, MISSING) for k in keys)
        require(all(type(x) in (str, int) for x in group), "present scalar partition fields")
        groups.setdefault(group, []).append(row)
    return groups


def coordinate(item):
    if type(item) is Millis:
        return item.value
    require(type(item) is int and -(2**31) <= item < 2**31, "int32 or date axis")
    return item


def fill(rows, arg, rules, scope, *, ordered=False):
    fields(arg, ["output"], ["sortBy", "partitionBy", "partitionByFields"])
    if "partitionBy" in arg and "partitionByFields" in arg:
        raise ExpressionFailure("gaps.partition_mode")
    keys = partition_fields(arg)
    sort = arg.get("sortBy", {})
    output = arg["output"]
    require(type(output) is dict and output and type(sort) is dict, "output and sort documents")
    linear, unsorted = False, False
    for name, spec in output.items():
        simple(name)
        require(name not in keys and name not in sort, "stable sort and partition fields")
        fields(spec, [], ["value", "method"])
        if not spec:
            rules.add("gaps.no_instruction")
            continue
        if len(spec) != 1 or "method" in spec and spec["method"] not in ("linear", "locf"):
            raise ExpressionFailure("gaps.target")
        if "method" in spec:
            if not sort:
                if spec["method"] == "linear":
                    raise ExpressionFailure("gaps.order")
                unsorted = True
                rules.add("gaps.incoming")
            linear |= spec["method"] == "linear"
    if unsorted and not ordered:
        require(len(output) == 1 and not keys and "partitionBy" not in arg, "one unordered carry operation")
        return CarryRows(rows, next(iter(output)))
    if not any(output.values()):
        return [r.copy() for r in rows]
    if linear and len(sort) != 1:
        raise ExpressionFailure("gaps.linear_key")
    require(len(sort) <= 1 and all(type(n) is int and n in (-1, 1) for n in sort.values()), "one sort key")
    result, seen = [], set()
    for group in partitions(rows, keys, arg, rules, scope).values():
        axis = []
        if sort:
            key, direction = next(iter(sort.items()))
            simple(key)
            require(len({type(r.get(key)) for r in group}) == 1, "uniform fill axis")
            group.sort(key=lambda r: coordinate(r.get(key)), reverse=direction < 0)
            axis = [coordinate(r[key]) for r in group]
            if len(set(axis)) != len(axis):
                if linear:
                    raise ExpressionFailure("gaps.linear_key")
                require(False, "ambiguous carry order")
            if linear and seen.intersection(axis):
                rules.add("gaps.independent")
            seen.update(axis)
        for i, row in enumerate(group):
            new = row.copy()
            for key, spec in output.items():
                if not spec:
                    continue
                if "method" in spec:
                    rules.add("gaps." + spec["method"])
                if not series.absent(row.get(key, MISSING)):
                    continue
                if "value" in spec:
                    rules.add("gaps.value")
                    replacement = value(spec["value"], row, rules, scope)
                    require(replacement is not MISSING, "defined replacement")
                else:
                    source = [r.get(key, MISSING) for r in group]
                    replacement = series.fill(source, i, spec["method"] == "linear", axis)
                new[key] = replacement
            result.append(new)
    return result


def calendar_axis(lower, upper, unit, step):
    points = []
    while lower < upper:
        require(len(points) < 128, "bounded expansion")
        points.append(lower)
        lower = shift(lower, unit, step, "UTC", set()).value
    return points


def densify(rows, arg, rules, scope):
    fields(arg, ["field", "range"], ["partitionByFields"])
    field = arg["field"]
    if type(field) is str and field.startswith("$"):
        raise ExpressionFailure("gaps.field")
    simple(field)
    keys = partition_fields(arg)
    require(field not in keys, "independent axis")
    spec = arg["range"]
    fields(spec, ["bounds", "step"], ["unit"])
    bounds, step = spec["bounds"], spec["step"]
    present = [r[field] for r in rows if r.get(field) is not None]
    if present and all(type(v) in (float, Decimal128) for v in present):
        from .numeric_grid import grid

        require(not keys and "unit" not in spec and len(rows) == len(present),
                "one numeric partition without missing coordinates or units")
        return grid(rows, field, step, bounds, rules)
    axis_values = present
    if not present:
        require(not keys and type(bounds) is list and len(bounds) == 2, "unpartitioned explicit grid")
        axis_values = bounds
        rules.add("gaps.empty_grid")
    if any(field in row and row[field] is None for row in rows):
        rules.add("gaps.null_axis")
    require(all(type(x) in (int, Millis) for x in axis_values), "date or int32 series")
    if len(set(map(type, axis_values))) != 1 or ("unit" in spec) != (type(axis_values[0]) is Millis):
        raise ExpressionFailure("gaps.axis")
    dates = type(axis_values[0]) is Millis
    if dates and type(step) is float and not step.is_integer():
        raise ExpressionFailure("gaps.time_step")
    require(type(step) is int and step > 0, "positive integral steps")
    calendar = dates and spec["unit"] in MONTHS
    if calendar:
        rules.add("gaps.calendar")
    elif dates:
        require(spec["unit"] in WIDTH, "fixed UTC date step")
        step *= WIDTH[spec["unit"]]
        rules.add("gaps.dates")
    if type(bounds) is list:
        require(len(bounds) == 2, "explicit bounds pair")
        if any(type(x) is not type(axis_values[0]) for x in bounds):
            raise ExpressionFailure("gaps.bounds_type")
        start, stop = map(coordinate, bounds)
        require(start <= stop, "ordered bounds")
        rules.add("gaps.equal" if start == stop else "gaps.explicit")
    else:
        require(bounds in ("full", "partition") and (bounds == "full" or keys), "range scope")
        rules.add("gaps." + bounds)
    all_values = [coordinate(x) for x in present]
    result = list(rows)
    groups = partitions(rows, keys, arg, rules, scope) if keys else {(): rows}
    for group, members in groups.items():
        positions = {coordinate(r[field]) for r in members if r.get(field) is not None}
        require(positions or not keys, "nonempty partition")
        if type(bounds) is not list:
            extent = all_values if bounds == "full" else positions
            start, stop = min(extent), max(extent) + 1
            if not calendar and bounds == "full" and min(positions) == start + step:
                rules.add("gaps.occupied")
        axis = calendar_axis(start, stop, spec["unit"], step) if calendar else range(start, stop, step)
        require(len(axis) <= 128, "bounded expansion")
        for x in axis:
            if x not in positions:
                result.append({**dict(zip(keys, group, strict=True)), field: Millis(x) if dates else x})
    return result
