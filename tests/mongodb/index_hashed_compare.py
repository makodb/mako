"""Hashed command comparisons, with explicit diagnostic and sort limits.

The failed-build collection-scan progress clause is retained in captures but
not compared. Mako's builder still scans identifier order and lacks MongoDB's
record-position diagnostics. Nonbinary collation and explain replies are also
outside these command-result checks.
"""
from collections import Counter
from decimal import Decimal
import re
from uuid import UUID
from bson import BSON, Binary, Decimal128, Int64
from bson.raw_bson import RawBSONDocument
from bulk_write_cases import canonical


def decode(raw):
    return BSON(bytes.fromhex(raw)).decode()


def encoded(document):
    return BSON.encode(document).hex()


def normalized(row):
    replies = []
    for position, raw in enumerate(row['trace']):
        reply = decode(raw)
        if 'cursor' in reply:
            cursor = reply['cursor']
            assert isinstance(cursor['id'], Int64)
            for document in cursor.get('firstBatch', []):
                if (isinstance(document, dict) and document.get('type') == 'collection'
                        and isinstance(document.get('info'), dict)):
                    info = document['info']
                    if 'uuid' in info:
                        value = info['uuid']
                        assert isinstance(value, Binary) and value.subtype == 4 and len(value) == 16
                        info['uuid'] = '<UUID>'
        message = reply.get('errmsg', '')
        if message.startswith('Index build failed: '):
            command = decode(row['commands'][position])
            assert command.get('createIndexes') == 'rows'
            assert reply['ok'] == 0 and reply['code'] in [16766, 16764, 31303]
            uuid = r'([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})'
            match = re.match(r'\AIndex build failed: ' + uuid
                             + r': Collection (index_hashed_[a-z_]+_probe\.rows) \( '
                             + uuid + r' \) :: caused by :: ', message)
            assert match, message
            UUID(match[1])
            UUID(match[3])
            tail = message[match.end():]
            empty = f'index build on empty collection failed: {match[1]} :: caused by :: '
            if tail.startswith('index build on empty collection failed: '):
                assert tail.startswith(empty)
                tail = 'index build on empty collection failed: <build UUID> :: caused by :: ' + tail[len(empty):]
            initialization = (f'Caught exception during index builder ((None)) initialization '
                              f'on namespace{match[2]} ({match[3]}). ')
            if tail.startswith('Caught exception during index builder '):
                assert tail.startswith(initialization)
                tail = (f'Caught exception during index builder ((None)) initialization '
                        f'on namespace{match[2]} (<collection UUID>). ' + tail[len(initialization):])
            if tail.startswith('collection scan stopped. '):
                assert reply['code'] == 16766
                progress = re.match(
                    r'\Acollection scan stopped\. totalRecords: ([0-9]+); durationMillis: [0-9]+ms; '
                    r'phase: collection scan; collectionScanPosition: (\(None\)|RecordId\([0-9]+\)); '
                    r'readSource: kNoTimestamp :: caused by :: ', tail)
                assert progress, tail
                assert (int(progress[1]) == 0) == (progress[2] == '(None)')
                tail = tail[progress.end():]
                assert tail.startswith('Error: hashed indexes do not currently support array values. Found array at path: ')
            reply['errmsg'] = (f'Index build failed: <build UUID>: Collection {match[2]} '
                               f'( <collection UUID> ) :: caused by :: ' + tail)
        replies.append(canonical(RawBSONDocument(BSON.encode(reply))))
    return replies


def equal_sort_value(left, right):
    if left is None or right is None:
        return left is None and right is None
    def numeric(value):
        return isinstance(value, (int, float, Decimal128)) and not isinstance(value, bool)
    if numeric(left) and numeric(right):
        def decimal(value):
            return value.to_decimal() if isinstance(value, Decimal128) else Decimal(value)
        return decimal(left) == decimal(right)
    return encoded({'value': left}) == encoded({'value': right})


def equal_ties(left, right, pattern):
    # Wrapping prevents BSON.encode from moving a document's _id field first.
    def token(document):
        return encoded({'document': document})
    return (Counter(map(token, left)) == Counter(map(token, right))
            and len(left) == len(right)
            and all(all(equal_sort_value(x.get(field), y.get(field)) for field in pattern)
                    for x, y in zip(left, right)))


def has_sort(value):
    if isinstance(value, dict):
        return value.get('stage') == 'SORT' or any(has_sort(v) for v in value.values())
    return isinstance(value, list) and any(has_sort(v) for v in value)


def equivalent(actual, expected, kind):
    assert actual['case'] == expected['case']
    left, right = normalized(actual), normalized(expected)
    if left == right:
        return True
    if kind not in ['read', 'collision']:
        return False
    explanation = decode(expected['explain'])
    blocking = has_sort(explanation.get('queryPlanner', {}).get('winningPlan', {}))
    if not blocking and 'stages' in explanation:
        blocking = any('$sort' in stage or has_sort(
            stage.get('$cursor', {}).get('queryPlanner', {}).get('winningPlan', {}))
            for stage in explanation['stages'])
    command = decode(expected['commands'][0] if kind == 'read' else expected['command'])
    pattern = command.get('sort')
    if pattern is None:
        pattern = next((stage['$sort'] for stage in command.get('pipeline', []) if '$sort' in stage), None)
    if not blocking or pattern is None or len(left) != len(right):
        return False
    left, right = [decode(raw) for raw in left], [decode(raw) for raw in right]
    if kind == 'read':
        for x, y in zip(left[:2], right[:2], strict=True):
            if 'cursor' not in x or 'cursor' not in y:
                return False
            if not equal_ties(x['cursor']['firstBatch'], y['cursor']['firstBatch'], pattern):
                return False
            x['cursor']['firstBatch'] = y['cursor']['firstBatch']
    else:
        if not all(len(x.get('rows', [])) == len(y.get('rows', [])) for x, y in zip(left, right)):
            return False
        if not equal_ties([d for x in left for d in x.get('rows', [])],
                          [d for y in right for d in y.get('rows', [])], pattern):
            return False
        for x, y in zip(left, right):
            if 'rows' in x:
                x['rows'] = y['rows']
    return list(map(encoded, left)) == list(map(encoded, right))


def compare(addresses, client, capture, kind):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        if expected is not None:
            differences = [row['case'] for row, wanted in zip(rows, expected, strict=True)
                           if not equivalent(row, wanted, kind)]
            assert not differences, (kind, len(differences), differences[:20])
        expected = rows
    return len(expected)
