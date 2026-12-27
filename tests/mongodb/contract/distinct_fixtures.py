"""Literal fixtures in the pinned MongoDB distinct semantics test. Never run JavaScript."""

import ast
import re


PATH = "release/jstests/core/query/distinct/distinct_semantics.js"


def literal(node):
    if type(node) is ast.Dict:
        result = {}
        for field, value in zip(node.keys, node.values, strict=True):
            if type(field) is ast.Name:
                key = field.id
            elif type(field) is ast.Constant and type(field.value) is str:
                key = field.value
            else:
                raise ValueError("nonliteral distinct field")
            if key in result:
                raise ValueError("duplicate distinct field")
            result[key] = literal(value)
        return result
    if type(node) is ast.List:
        return [literal(v) for v in node.elts]
    if type(node) is ast.Constant and type(node.value) in (str, int, float):
        return node.value
    if (type(node) is ast.UnaryOp and type(node.op) is ast.USub and type(node.operand) is ast.Constant
            and type(node.operand.value) is int):
        return -node.operand.value
    if type(node) is ast.Name:
        if node.id == "null":
            return None
        if node.id == "undefined":
            return {"$undefined": True}
    if (type(node) is ast.Call and type(node.func) is ast.Name and node.func.id in ("NumberDecimal", "NumberInt")
            and len(node.args) == 1 and not node.keywords and type(node.args[0]) is ast.Constant
            and type(node.args[0].value) is int):
        key = "$numberDecimal" if node.func.id == "NumberDecimal" else "$numberInt"
        return {key: str(node.args[0].value)}
    raise ValueError(f"unsupported distinct fixture at line {node.lineno}")


def extract(docs):
    source = docs[PATH]
    start = "const testCases = "
    if (source.count(start) != 1 or "expected: testCase.result," not in source or
            "expected: testCase.resultWithIndex ? testCase.resultWithIndex : testCase.result," not in source):
        raise ValueError("review distinct result selection")
    before, cases = source.split(start)
    cases, end, _ = cases.partition("\n];")
    if not end:
        raise ValueError("missing distinct test array")
    cases += "\n]"
    # Comments and the two unquoted operator keys are the only non-Python
    # literal syntax in this table. Keep line numbers for the source index.
    text = re.sub(r"//[^\n]*|/\*.*?\*/", lambda m: "\n" * m[0].count("\n"), cases, flags=re.S)
    text = re.sub(r"(\$(?:gt|type))(?=\s*:)", r'"\1"', text)
    nodes = ast.parse(text, mode="eval").body
    if type(nodes) is not ast.List:
        raise ValueError("expected distinct test array")
    for n, node in enumerate(nodes.elts, 1):
        value = literal(node)
        issues = re.findall(r"SERVER-\d+", "\n".join(cases.splitlines()[node.lineno - 1:node.end_lineno]))
        if (type(value) is not dict or not {"docs", "field", "result"} <= value.keys()
                or value.keys() - {"docs", "field", "result", "filter", "index", "resultWithIndex"}
                or len(issues) != int("resultWithIndex" in value)):
            raise ValueError(f"review distinct test {n}")
        yield {"path": PATH, "case": n, "line": node.lineno + before.count("\n"),
               "last": node.end_lineno + before.count("\n"), "issue": issues[0] if issues else None, **value}
