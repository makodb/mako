"""Interior membership on a grid and finite GeoJSON predicates on a sphere."""

from math import atan2, cos, hypot, isfinite, radians, sin

from .predicate import NUMBERS
from .query import fields, simple
from .terms import fail, require


PLANAR = {"bits", "min", "max"}
SPHERICAL = {"2dsphereIndexVersion", "coarsestIndexedLevel", "finestIndexedLevel"}
REGIONS = {"$geoWithin", "$geoIntersects"}


def pair(item, spherical=False):
    require(type(item) is list and len(item) == 2 and all(type(x) in NUMBERS and isfinite(x)
            and abs(x) <= 1024 for x in item), "finite coordinate pair")
    x, y = item
    require(not spherical or abs(x) <= 180 and abs(y) <= 90, "valid longitude and latitude")
    return x, y


def point(value, spherical):
    if type(value) is dict:
        fields(value, ["type", "coordinates"])
        require(value["type"] == "Point" and spherical, "GeoJSON point on a sphere")
        value = value["coordinates"]
    return pair(value, spherical)


def definition(spec, rows, rules):
    key, = spec["key"]
    planar = spec["key"][key] == "2d"
    fields(spec, ["name", "key"], PLANAR if planar else SPHERICAL)
    if planar:
        lower, upper = spec.get("min", -180), spec.get("max", 180)
        bits = spec.get("bits", 26)
        require(all(type(n) is int for n in (lower, upper, bits)) and lower < upper, "planar index options")
        if not 1 <= bits <= 32:
            rules.add("geo.bits")
            return fail()
    else:
        require(spec.get("2dsphereIndexVersion", 3) == 3, "version 3 sphere index")
        if "coarsestIndexedLevel" in spec or "finestIndexedLevel" in spec:
            a, b = spec.get("coarsestIndexedLevel"), spec.get("finestIndexedLevel")
            require(type(a) is int and type(b) is int, "paired integer levels")
            if not 0 <= a <= b <= 30:
                rules.add("geo.levels")
                return fail()
    rules.add("geo.flat_index" if planar else "geo.sphere_index")
    for row in rows:
        loc = row.get(key)
        if loc in (None, []):
            require(not planar, "sparse 2dsphere")
            continue
        if not planar and type(loc) is dict and loc.get("type") != "Point":
            from .geo_arcs import checked
            checked(loc)
            rules.add("geo.shape_index")
            continue
        xy = point(loc, not planar)
        if planar:
            require(all(lower < n < upper for n in xy), "interior index coordinates")
    return None


def vector(xy):
    lng, lat = map(radians, xy)
    return cos(lat) * cos(lng), cos(lat) * sin(lng), sin(lat)


def cross(a, b):
    x, y, z = a
    u, v, w = b
    return y * w - z * v, z * u - x * w, x * v - y * u


def dot(a, b):
    return sum(x * y for x, y in zip(a, b, strict=True))


def separation(left, right):
    a, b = vector(left), vector(right)
    return atan2(hypot(*cross(a, b)), dot(a, b))


def convex(vertices):
    require(type(vertices) is list and len(vertices) >= 3, "polygon corners")
    mapped = [(*pair(p), 1) for p in vertices]
    normals = []
    for i, a in enumerate(mapped):
        j = (i + 1) % len(mapped)
        normal = cross(a, mapped[j])
        others = [dot(normal, p) for k, p in enumerate(mapped) if k not in (i, j)]
        require(all(v > 1e-9 for v in others) or all(v < -1e-9 for v in others), "strictly convex polygon")
        normals.append(normal if others[0] > 0 else tuple(-x for x in normal))

    def inside(p):
        margin = min(dot(normal, (*p, 1)) for normal in normals)
        require(abs(margin) > 1e-9, "indeterminate polygon boundary")
        return margin > 0

    return inside


def region(name, shape, rules):
    require(type(shape) is dict and len(shape) == 1, "one shape")
    op, arg = next(iter(shape.items()))
    require(name == "$geoWithin" or name == "$geoIntersects" and op == "$geometry", "geometry shape")
    rules.add("geo.within" if name == "$geoWithin" else "geo.intersects")
    if op == "$geometry":
        from .geo_arcs import relation
        return True, relation(name, arg, rules)
    if op == "$polygon":
        rules.add("geo.polygon")
        return False, convex(arg)
    require(type(arg) is list and len(arg) == 2, "two shape arguments")
    if op == "$box":
        (a, b), (c, d) = map(pair, arg)
        require(a < c and b < d, "opposite corners")
        rules.add("geo.box")
        return False, convex([[a, b], [c, b], [c, d], [a, d]])
    require(op in ("$center", "$centerSphere"), "supported region")
    sphere = op == "$centerSphere"
    origin, radius = pair(arg[0], sphere), arg[1]
    require(type(radius) in NUMBERS and 0 < radius < (3 if sphere else 1024), "bounded radius")
    rules.add("geo.circle" if not sphere else "geo.cap")

    def inside(p):
        distance = separation(origin, p) if sphere else hypot(p[0] - origin[0], p[1] - origin[1])
        require(abs(distance - radius) > 1e-9, "indeterminate circle boundary")
        return distance < radius

    return sphere, inside


def clause(key, spec, rules):
    simple(key)
    require(len(spec) == 1, "one region predicate")
    name, shape = next(iter(spec.items()))
    sphere, inside = region(name, shape, rules)

    def match(row):
        item = row.get(key)
        if type(item) is dict and not sphere:
            # A stored Point supplies coordinates even when the operand
            # must use legacy pairs. Validate its geographic bounds first.
            coords = point(item, True)
            rules.add("geo.point_" + next(iter(shape))[1:])
            return inside(coords)
        if item in (None, []):
            return False
        if "$geometry" in shape:
            return inside(item)
        if sphere and type(item) is dict and item.get("type") != "Point":
            from .geo_arcs import checked, vertices
            require(shape["$centerSphere"][1] < radians(90), "geodesically convex spherical cap")
            parts, _, _ = checked(item)
            rules.add("geo.cap_shapes")
            return all(inside(p) for p in vertices(parts))
        return inside(point(item, sphere))

    return match
