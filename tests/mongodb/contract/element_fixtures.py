"""Read the single-document projection examples as literal data. Never execute the JS."""

import ast
import re


PATH = "release/jstests/core/query/elemmatch/elemmatch_projection.js"
CALL = re.compile(r"^testSingleDocument\((.*?)\);", re.MULTILINE | re.DOTALL)


def literal(node):
    if type(node) is ast.Dict:
        result = {}
        for k, v in zip(node.keys, node.values, strict=True):
            if type(k) is ast.Name:
                key = k.id
            elif type(k) is ast.Constant and type(k.value) is str:
                key = k.value
            else:
                raise ValueError("expected element projection field")
            if key in result:
                raise ValueError("duplicate element projection field")
            result[key] = literal(v)
        return result
    if type(node) is ast.List:
        return [literal(item) for item in node.elts]
    if type(node) is ast.Constant and type(node.value) in (int, str, float):
        return node.value
    if type(node) is ast.UnaryOp and type(node.op) is ast.USub and type(node.operand) is ast.Constant:
        if type(node.operand.value) is int:
            return -node.operand.value
    if type(node) is ast.Name:
        if node.id == "true":
            return True
        if node.id == "fixedDate":
            return {"$date": 1234}
    if type(node) is ast.BinOp and type(node.op) is ast.Mult and ast.unparse(node) == "12 * 15":
        return 180
    if type(node) is ast.Call and ast.unparse(node) == "db.getName()":
        return "contract"
    if type(node) is ast.Call and type(node.func) is ast.Name and not node.keywords:
        if node.func.id == "ObjectId" and not node.args:
            return {"$oid": "0102030405060708090a0b0c"}
        if node.func.id == "DBRef" and len(node.args) == 3:
            collection, key, database = node.args
            if (type(collection) is ast.Constant and type(collection.value) is str and type(key) is ast.Constant
                    and type(key.value) is str and ast.unparse(database) == "db.getName()"):
                return {"$ref": collection.value, "$id": key.value, "$db": "contract"}
    raise ValueError("unexpected element projection input")


def example(text):
    # Translate the bare dollar keys, the one regex in the pinned input.
    text = re.sub(r"(?<=[{,])([ \n]*)(\$[a-zA-Z]+):", r'\1"\2":', text)
    text = text.replace("new ObjectId(", "ObjectId(").replace("new DBRef(", "DBRef(")
    text = text.replace("/ring2/", '{"$regexLiteral": "ring2"}')
    tree = ast.parse("(" + text + ")", mode="eval").body
    if type(tree) is not ast.Tuple or len(tree.elts) != 3 or not all(type(n) is ast.Dict for n in tree.elts):
        raise ValueError("expected projection, input, output")
    return tuple(map(literal, tree.elts))


def extract(docs):
    script = docs[PATH]
    tests = list(CALL.finditer(script))
    if (len(tests) != 31 or "delete actualOutput._id;" not in script
            or "assert.eq(actualOutput, expectedOutput);" not in script):
        raise ValueError("unexpected element projection tests")
    for index, match in enumerate(tests, 1):
        selection, source, result = example(match[1])
        yield {"case": index, "line": script.count("\n", 0, match.start()) + 1,
               "projection": selection, "input": source, "expected": result}
