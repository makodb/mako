"""MongoDB geographic index specifications, stored keys, write errors and hints."""
from bson import Decimal128, Int64
from pymongo.errors import DuplicateKeyError
from pymongo.server_api import ServerApi

from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from geo_predicates_cases import AREA, BOX, CORNER, DATE_LINE, INNER, INTERSECT, ORIGIN, OUTER, PLACE, RING, WITHIN
from geo_predicates_cases import collection, geo, point, polygon
from validate_cases import normalize as normalize_validate

DB = "geo_indexes_probe"
SPHERE, PLANE = "2dsphere", "2d"
TYPES = [PLANE, SPHERE]
PICK = {"_id": 1}


def create(name, kind=None, key=None, **options):
    spec = {"key": key if key is not None else {"loc": kind}, "name": "g", **options}
    return {"createIndexes": name, "indexes": [spec]}


def specs(kind):
    for key in [
        {"loc": kind}, {"_id": kind}, {"loc": kind, "tag": 1}, {"tag": 1, "loc": kind},
        {"loc": kind, "a": 1, "b": -1}, {"loc": kind, "b": kind}, {"a.b": kind, "a.z": 1},
        *[{"loc": kind, "b": direction} for direction in [
            0, 1, -1, 2, False, None, {}, [], "text", "hashed", PLANE, SPHERE]],
    ]:
        yield {"key": key}
    for key in ["bits", "min", "max", "2dsphereIndexVersion"]:
        for value in [None, False, True, "5", {}, [], -1, 0, 0.5, 1, 2, 2.5, 3, 4,
                      Int64(5), Decimal128("3.00"), 12, 26, 31, 32, 33, 180, 400, 2**40,
                      float("inf"), float("-inf"), float("nan")]:
            yield {key: value}
    for opts in [
        {"min": 0, "max": 0}, {"min": 0, "max": 1}, {"min": 6, "max": -1}, {"min": -2.25, "max": 1.5},
        {"max": 10, "min": -5, "bits": 24}, {"bits": 10, "min": 0, "max": 100, "sparse": False},
        {"unique": True}, {"unique": False}, {"hidden": True}, {"sparse": True}, {"sparse": False},
        {"expireAfterSeconds": 1}, {"partialFilterExpression": {"active": True}},
        {"prepareUnique": True}, {"background": True}, {"v": 1}, {"v": 2},
    ]:
        yield opts


def index_commands():
    yield "clear", [], {"dropDatabase": 1}
    for kind in TYPES:
        for i, opts in enumerate(specs(kind)):
            name = f"spec_{kind}_{i}"
            yield f"spec-{kind}-{i}", [], create(name, kind, **opts)
        for strict in [False, True]:
            yield f"strict-{kind}-{strict}", [], {
                **create(f"strict_{kind}_{strict}",kind), "apiVersion": "1", "apiStrict": strict,
            }


def list_cases():
    for kind in TYPES:
        for i, opts in enumerate([
            {}, {"unique": True}, {"hidden": True}, {"sparse": False}, {"bits": 5},
            {"max": 16, "min": 2, "bits": 11, "unique": True, "hidden": True, "sparse": False},
            {"prepareUnique": True}, {"min": -0.1, "max": 1.2, "bits": 1, "expireAfterSeconds": 1},
            {"2dsphereIndexVersion": 1}, {"2dsphereIndexVersion": 2},
            {"bits": 7.8, "min": Decimal128("-90.5"), "max": Int64(200)},
            {"partialFilterExpression": {"active": True}},
        ]):
            name = f"catalog_{kind}_{i}"
            yield f"catalog-{kind}-{i}", name, create(name, kind, **opts)


def locations():
    return [
        None, "", 5, False, {}, [], [None], [1], ["a", 1], [1, "a"], [1, 2, 3],
        {"x": 1, "y": 2, "tag": True}, [INNER, OUTER], [1, OUTER], [ORIGIN, "bad"],
        [ORIGIN, None], [ORIGIN, {}], [181, 1], [180, 90], [-180, 90], [0, 179], [0, 91],
        [1, -180], point(INNER), polygon(RING), geo("LineString", [ORIGIN, CORNER]),
        [point(ORIGIN), point(CORNER)], geo("MultiPoint", [ORIGIN, CORNER]), {"a": ORIGIN, "b": INNER},
        point([181, 90]), [float("nan"), 0], [0, float("inf")], point([1, 2, 3]),
        collection(point(INNER)), geo("MultiPolygon", [[RING]]), {"type": "LineString"},
        point([]), polygon([ORIGIN, CORNER]), [Decimal128("1.5"), Int64(4)], [[1], [2]],
        [[], []], {"x": 1}, {"x": 1, "y": 1, **point(OUTER)}, [1, 2, "name"],
        [0, 0], [0, 1], [1, 0], [1, 1], [2, 2], [-1, -2], [179, -88], [175, 90],
    ]


def unique_sets():
    yield "grid", PLANE, {}
    yield "custom", PLANE, {"bits": 4, "min": -180, "max": 180}
    yield "fine", PLANE, {"bits": 32, "min": -200, "max": 200}
    for version in (1, 2, 3):
        yield f"sphere_{version}", SPHERE, {"2dsphereIndexVersion": version}


def mutations():
    for label, kind, opts in unique_sets():
        name = f"data_{label}"
        yield f"data-new-{label}", [], create(name, kind, **opts)
        yield f"data-missing-{label}", [], {"insert": name, "documents": [{"_id": -1}]}
        for i, val in enumerate(locations()):
            yield f"data-{label}-{i}", [], {"insert": name, "documents": [{"_id": i, "loc": val}]}
        yield f"data-validate-{label}", [], {"validate": name}
        yield f"data-count-{label}", [], {"count": name}
        yield f"data-hint-{label}", [], {"count": name, "hint": "g"}
        yield f"data-valid-{label}", [], {"distinct": name, "key": "_id"}
        # A duplicate error exposes the key's original BSON type and bytes.
        unique = f"unique_{label}"
        yield f"keys-new-{label}", [], create(unique, key={"loc": kind, "n": 1}, unique=True, **opts)
        for i, pair in enumerate([
            ORIGIN, INNER, OUTER, [-180, -90], [180, 90], [179.5, 45.5], [-120.1, -4.99],
            [-71.09745, 42.37789], [0.001, 0.001], [-0.0001, 0], [2, 1], [-1, 20], [0, 90],
            [45, -27], [1, 2, "label"], {"lon": 3, "lat": 5}, [Int64(3), Decimal128("4.5")],
        ]):
            command = {"insert": unique, "documents": [{"_id": i*2+j, "loc": pair, "n": i} for j in range(2)]}
            yield f"keys-{label}-{i}", [], command
        yield f"keys-validate-{label}", [], {"validate": unique}
        yield f"keys-count-{label}", [], {"count": unique, "hint": "g"}


def read_catalog():
    for label, name, _ in list_cases():
        for batch in (0, 1, 2):
            yield f"{label}-{batch}", {"listIndexes": name, "cursor": {"batchSize": batch}}, []


def plans():
    for kind in TYPES:
        for suffix, fields, options in [
            ("point", {"loc": kind}, {}),
            ("compound", {"loc": kind, "tag": 1}, {}),
            ("partial", {"loc": kind}, {"partialFilterExpression": {"tag": 1}}),
            ("hidden", {"loc": kind}, {"hidden": True}),
            ("dotted", {"a.p": kind, "a.t": -1}, {}),
        ]:
            name = f"scan_{kind}_{suffix}"
            values = [INNER, OUTER, ORIGIN, [-1, -2], [178, 89], None, [], None]
            if kind == PLANE:
                values.extend([[INNER, OUTER], [ORIGIN, CORNER]])
            else:
                values.extend([point(INNER), geo("MultiPoint", [ORIGIN, OUTER])])
            docs = [{"_id": i, "tag": i % 2, "loc": v, "a": [{"p": v, "t": i}]}
                    for i, v in enumerate(values)]
            docs.append({"_id": 20, "tag": 1})
            if suffix == "dotted":
                docs.append({"_id": 21, "a": [{"p": INNER, "t": 2}, {"p": OUTER, "t": 3}]})
            yield name, fields, options, docs


def coverings():
    for version in (2, 3):
        name = f"cover_{version}"
        yield f"cover-create-{version}", [], create(
            name, key={"loc": SPHERE, "n": 1}, unique=True, **{"2dsphereIndexVersion": version})
        for i, size in enumerate([.1, .5, 1., 2., 3., 4., 5.]):
            shape = polygon([ORIGIN, [size, 0], [size, size], [0, size], ORIGIN])
            command = {"insert": name, "documents": [{"_id": 2*i+j, "loc": shape, "n": i} for j in range(2)]}
            yield f"cover-shape-{version}-{i}", [], command
            yield f"cover-validate-{version}-{i}", [], {"validate": name}


def distributed_points():
    # Sample the antimeridian and poles, every cube face, and coordinates
    # on both sides of S2 and Morton cell boundaries.
    points = [[(i*71) % 359 - 179, (i*43) % 179 - 89] for i in range(120)]
    points += [[x, y] for x in (-180, -179, -1, 0, 1, 179, 180) for y in (-90, -1, 0, 1, 90)]
    points.extend([[0, 2], [2, 0], [2, 2], [-.001, 0], [.001, 0]])
    return [{"_id": i, "loc": value} for i, value in enumerate(points)]


def regions(kind):
    for center in [ORIGIN, [175, 10], [90, -83], [-75, 80], [-125, -20]]:
        for radius in (0, .04, .5, 1.8, 3.2):
            yield {WITHIN: {"$centerSphere": [center, radius]}}
    if kind == SPHERE:
        for shape in [polygon(RING), polygon(DATE_LINE), geo("LineString", [[-179, 0], [179, 0]]),
                      point(ORIGIN), point([180, 1]), point([0, 90])]:
            yield {INTERSECT: {"$geometry": shape}}
    else:
        yield {WITHIN: BOX}
        yield {WITHIN: {"$center": [[-179, -80], 15]}}
        yield {WITHIN: {"$polygon": [[-150, 0], [150, 40], [0, 90]]}}


def write_commands():
    yield from index_commands()
    for label, _, command in list_cases():
        yield f"create-{label}", [], command
    yield from mutations()
    yield from coverings()
    for kind in TYPES:
        name = f"world_{kind}"
        yield f"world-seed-{kind}", [], {"insert": name, "documents": distributed_points()}
        yield f"world-build-{kind}", [], create(name, kind)
    for name, fields, options, docs in plans():
        yield f"seed-{name}", [], {"insert": name, "documents": docs}
        yield f"build-{name}", [], create(name, key=fields, **options)
        yield f"change-{name}", [], {"update": name, "updates": [
            {"q": {"_id": 1}, "u": {"$set": {"loc": INNER, "a": [{"p": CORNER, "t": 0}]}}},
            {"q": {"_id": 0}, "u": {"$unset": {"loc": "", "a": ""}}},
        ]}
        yield f"invalid-{name}", [], {"update": name, "updates": [
            {"q": {"_id": 1}, "u": {"$set": {"loc": [199, 222], "a": [{"p": [199, 222]}]}}}]}
        yield f"remove-{name}", [], {"delete": name, "deletes": [{"q": {"_id": 4}, "limit": 1}]}
        yield f"changed-validate-{name}", [], {"validate": name}


def cursor_commands():
    yield from read_catalog()
    for kind in TYPES:
        for i, region in enumerate(regions(kind)):
            for j, hint in enumerate(["g", {"$natural": 1}]):
                yield f"world-{kind}-{i}-{j}", {
                    "find": f"world_{kind}", "filter": {"loc": region}, "hint": hint,
                    "sort": PICK, "projection": PICK, "batchSize": 200,
                }, []
    for name, fields, _, _ in plans():
        path = next(iter(fields))
        for i, query in enumerate([
            {}, {path: {WITHIN: BOX}}, {path: {WITHIN: AREA}}, {path: {INTERSECT: PLACE}},
            {path: INNER}, {path: {"$exists": True}}, {path: None}, {"tag": 1}, {"a.t": 0}
        ]):
            for j, hint in enumerate([None, "g", fields, {"$natural": 1}]):
                command = {"find": name, "filter": query, "projection": PICK, "sort": PICK, "batchSize": 1}
                if hint:
                    command["hint"] = hint
                yield f"find-{name}-{i}-{j}", command, []
        for i, query in enumerate([
            {path: {"$not": {WITHIN: AREA}}}, {"$or": [{path: {WITHIN: BOX}}, {"tag": 1}]},
            {"$nor": [{path: {INTERSECT: PLACE}}]}, {path: {WITHIN: {"$centerSphere": [ORIGIN, .065]}}},
            {"$and": [{"tag": 1}, {path: {WITHIN: AREA}}]},
        ]):
            yield f"mixed-{name}-{i}", {
                "find": name, "filter": query, "projection": PICK, "sort": PICK, "batchSize": 20,
            }, []
        for i, hint in enumerate(["g", fields]):
            yield f"order-{name}-{i}", {
                "find": name, "filter": {}, "projection": PICK, "batchSize": 1, "hint": hint,
            }, []


def capture(address, client):
    return (capture_commands(address, client, DB, write_commands(), normalize=normalize_validate)
            + capture_pipeline(address, client, DB, [], cursor_commands()))


def geo_indexes_cases(addresses, client):
    checks = compare_pipeline(addresses, client, capture)
    for address in addresses:
        for options in [{}, {"server_api": ServerApi("1", strict=True)}]:
            with client(address, **options) as connection:
                db = connection[DB]
                places = db.driver
                places.drop()
                places.insert_many([{"_id": i, "loc": pair, "tag": i % 2}
                                    for i, pair in enumerate([ORIGIN, INNER, OUTER, [-179, 0], [179, 0], None])])
                pattern = [("loc", SPHERE), ("tag", 1)]
                name = places.create_index(pattern, unique=True)
                assert places.index_information()[name]["2dsphereIndexVersion"] == 3
                wraps = {"loc": {INTERSECT: {"$geometry": polygon(DATE_LINE)}}}
                assert [d["_id"] for d in places.find(wraps).hint(name).sort("_id").batch_size(1)] == [3, 4]
                assert places.count_documents({}, hint=name) == 5
                assert places.update_one({"_id": 1}, {"$set": {"loc": point([178, 1])}}).modified_count == 1
                try:
                    places.insert_one({"_id": 6, "loc": point(ORIGIN), "tag": 0})
                    raise AssertionError("duplicate location accepted")
                except DuplicateKeyError as err:
                    assert err.code == 11000
                assert [d["_id"] for d in places.find(wraps).hint(pattern).sort("_id")] == [1, 3, 4]
                places.drop_index(name)
                places.delete_one({"_id": 1})
                grid = places.create_index([("loc", PLANE)], min=-200, max=200, bits=18,
                                           partialFilterExpression={"tag": 0})
                assert [d["_id"] for d in places.find({}).hint(grid).sort("_id")] == [0, 2, 4]
                assert places.count_documents({"loc": {WITHIN: BOX}}, hint=grid) == 1
                places.drop_index(grid)
        # Only this suite owns the probe database. Leave no sparse indexes
        # behind for later server-wide validateDBMetadata commands.
        with client(address) as connection:
            connection.drop_database(DB)
    return checks + 16
