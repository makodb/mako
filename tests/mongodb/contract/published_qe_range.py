"""Compare independently evaluated range cases with the pinned automatic tests."""

import json

from mongo80 import decimal128, qe_range as r, queryable as q
from mongo80.terms import Decimal128
import published_queryable as published


REQUIRES = [{"minServerVersion": "8.0.0", "topologies": ["replicaset", "sharded", "load-balanced"],
             "csfle": {"minLibmongocryptVersion": "1.15.1"}}]


def requirements(domain):
    return [dict(REQUIRES[0], topologies=["replicaset"])] if domain.name == "Decimal" else REQUIRES


def typed(x):
    if type(x) is int:
        return {"$numberInt": str(x)}
    if type(x) is float:
        return {"$numberDouble": str(int(x)) if x < 0 else str(x)}
    if type(x) is Decimal128:
        return {"$numberDecimal": decimal128.render(x)}
    if type(x) is list:
        return list(map(typed, x))
    if type(x) is dict:
        return {k: typed(v) for k, v in x.items()}
    return published.ejson(x)


def operations(domain, case):
    for n in case.inputs:
        wrong = case.insert_error == r.WRONG
        val = domain.value(n, wrong=wrong)
        field = {"$numberDouble": "0"} if wrong and type(val) is float else typed(val)
        doc = {"_id": 0 if case.insert_error else n, domain.path: field}
        op = {"name": "insertOne", "arguments": {"document": doc}, "object": "coll"}
        if case.insert_error:
            op["expectError"] = {"errorContains": case.insert_error}
        yield op
    for query in case.queries:
        error = query.error(domain)
        predicate = typed(query.filter(domain))
        if query.wrong_type and not domain.fractional:
            predicate = {domain.path: {"$gte": {"$numberDouble": "0"}}}
        sort = domain.fractional if query.wrong_type else False
        op = {"name": case.mode, "object": "coll"}
        if error:
            op["expectError"] = {"errorContains": error}
        else:
            results = query.select(domain, case.inputs)
            sort = len(results) > 1
            op["expectResult"] = [{"_id": row["_id"], domain.path: typed(row[domain.path])} for row in results]
        if case.mode == "aggregate":
            pipeline = [{"$match": predicate}]
            if sort:
                pipeline.append({"$sort": {"_id": 1}})
            op["arguments"] = {"pipeline": pipeline}
        else:
            op["arguments"] = {"filter": predicate, **({"sort": {"_id": 1}} if sort else {})}
        yield op


def projection(domain, inputs):
    row, = inputs
    auto = {"keyVaultNamespace": q.vault.DB + "." + q.vault.COLL, "kmsProviders": {"local": {"key": row["local"]}}}
    entities = [{"client": {"id": "client0", "autoEncryptOpts": auto, "observeEvents": ["commandStartedEvent"]}},
                {"database": {"id": "db", "client": "client0", "databaseName": q.DB}},
                {"collection": {"id": "coll", "database": "db", "collectionName": q.COLL}}]
    seed = [{"databaseName": q.DB, "collectionName": q.COLL, "documents": [],
             "createOptions": {"encryptedFields": typed(domain.fields())}},
            {"databaseName": q.vault.DB, "collectionName": q.vault.COLL, "documents": row["documents"]}]
    tests = [{"description": c.label, "operations": list(operations(domain, c))} for c in r.scenarios(domain)]
    return {"description": domain.source.split("/")[-1].removesuffix(".json"), "schemaVersion": "1.25",
            "runOnRequirements": requirements(domain), "createEntities": entities, "initialData": seed, "tests": tests}


def cases(inputs, root=None):
    """Keep automatic analysis gated, also record the separate explicit check."""
    for domain in map(r.Domain, r.TYPES):
        expected = projection(domain, inputs)
        if root is not None:
            prose = root / "src/libmongoc/tests/client_side_encryption_prose/explicit_encryption"
            name = domain.path.removeprefix("encrypted")
            fields = json.loads((prose / f"range-encryptedFields-{name}.json").read_bytes())
            key = json.loads((prose / "key1-document.json").read_bytes())
            published.v.exact(fields, typed(domain.fields()))
            published.v.exact([key], inputs[0]["documents"])
            if domain.name == r.TYPES[0]:
                from mongo80 import qe_prose_equality
                for n, suffix in ((0, ""), (10, "-c10")):
                    source = json.loads((prose / f"encryptedFields{suffix}.json").read_bytes())
                    published.v.exact(source, typed(qe_prose_equality.schema(n)))
            actual = json.loads((root / "src/libmongoc/tests/json" / domain.source).read_bytes())
            if json.dumps(expected, sort_keys=True) != json.dumps(actual, sort_keys=True):
                raise ValueError(f"published range source changed for {domain.name}")
        for i, (case, test) in enumerate(zip(r.scenarios(domain), expected["tests"], strict=True)):
            item = {"suite": domain.source, "testIndex": i, "model": "qe_range",
                    "requires": ["automaticQueryAnalysis"], "fileRequirements": requirements(domain),
                    "localFixture": "qe_inputs", "encryptedFields": typed(domain.fields()), **test}
            if case.inputs and (case.insert_error != r.WRONG or domain.bounded):
                edges = case.inputs != (0, 1)
                item["explicitHistory"] = "qe-range-" + domain.name.lower() + ("-edges" if edges else "")
                if case.insert_error or any(p.error(domain) for p in case.queries):
                    item["explicitCheck"] = "reject"
                elif any(k in ("$eq", "$in") for p in case.queries for k, _ in p.terms):
                    item["explicitCheck"] = "singleton"
                else:
                    item["explicitCheck"] = "results"
            elif domain.bounded and not case.inputs and any(p.wrong_type for p in case.queries):
                item.update(explicitHistory="qe-range-bound-" + domain.name.lower(), explicitCheck="reject")
            elif not domain.bounded and (case.insert_error == r.WRONG or any(p.wrong_type for p in case.queries)):
                item.update(controlHistory="qe-control-range-" + domain.name.lower(), controlOperations=[0])
            yield item
