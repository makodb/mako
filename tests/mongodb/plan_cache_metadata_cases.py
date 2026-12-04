"""Ordered generic fields and processing budgets for planCacheClear."""
from itertools import product

from bson import BSON, Binary, Int64, Timestamp

from aggregate_cases import compare
from bulk_write_cases import raw_command
from compression_cases import exchange
from legacy_bson_cases import normalize
from read_deadline_cases import time_values
from read_preference_cases import preferences
from transaction_generic_cases import rawdoc, VALUES
from wire_bson_cases import raw_message

SID = {'id': Binary(bytes([215]) * 16, 4)}


def observe(rows, reference):
    pass


def deadline_requests():
    for target, value, help_value in product(['rows', 'missing', 1], time_values(), [False, True]):
        yield [target, str(value), help_value], rawdoc([
            ('planCacheClear', target), ('maxTimeMS', value), ('help', help_value),
            ('$db', 'plan_cache_metadata')]).raw
    for extra, value, reverse in product([
            ('lsid', {}), ('readConcern', {'level': 'majority'}),
            ('writeConcern', {}), ('query', {'$invalid': 1}),
            ('apiVersion', '2'), ('help', 'x'),
        ], [-1, 60000, 60000.5, None], [False, True]):
        fields = [('maxTimeMS', value), extra]
        if reverse:
            fields.reverse()
        yield ['phase', extra[0], str(value), reverse], rawdoc([
            ('planCacheClear', 'rows'), *fields, ('$db', 'plan_cache_metadata')]).raw


def generic_requests():
    for field, value, extra in product([
            'stmtId', 'stmtIds', 'clientOperationKey', '$clusterTime', '$configTime',
            '$topologyTime', 'encryptionInformation', 'unknown',
        ], VALUES, [[], [('help', True)], [('lsid', {})]]):
        yield ['generic', field, str(value), str(extra)], rawdoc([
            ('planCacheClear', 'rows'), (field, value), *extra,
            ('$db', 'plan_cache_metadata')]).raw
    clocks = [{}, {'unknown': 1}, {'clusterTime': Timestamp(1, 1)}]
    clocks += [{'clusterTime': value} for value in VALUES]
    clocks += [{'clusterTime': Timestamp(1, 1), 'signature': value} for value in VALUES]
    clocks += [{'clusterTime': Timestamp(1, 1), 'signature': {'hash': value, 'keyId': Int64(0)}}
               for value in VALUES]
    clocks += [{'clusterTime': Timestamp(1, 1), 'signature': {'hash': Binary(bytes(20)), 'keyId': value}}
               for value in VALUES]
    for number, clock in enumerate(clocks):
        yield ['clock', number], BSON.encode({'planCacheClear': 'rows', '$clusterTime': clock,
                                             '$db': 'plan_cache_metadata'})
    for label, value in preferences():
        yield ['routing', *label], BSON.encode({'planCacheClear': 'rows', '$readPreference': value,
                                               '$db': 'plan_cache_metadata'})


def duplicate_requests():
    fields = [('planCacheClear', 'rows'), ('query', {}), ('sort', {}), ('projection', {}),
              ('collation', {'locale': 'simple'}), ('maxTimeMS', 0), ('help', False),
              ('comment', {}), ('lsid', SID), ('txnNumber', Int64(1)), ('stmtId', 0),
              ('stmtIds', [0]), ('clientOperationKey', SID['id']),
              ('$clusterTime', {'clusterTime': Timestamp(1, 1)}),
              ('$configTime', Timestamp(1, 1)), ('$topologyTime', Timestamp(1, 1)),
              ('$readPreference', {'mode': 'primary'}), ('readConcern', {}),
              ('writeConcern', {}), ('apiVersion', '1'), ('apiStrict', False),
              ('apiDeprecationErrors', False), ('$db', 'plan_cache_metadata'), ('unknown', 1)]
    for field, value in fields:
        for first, second in [(value, value), (None, value), (value, None),
                              ('bad', value), (value, 'bad')]:
            for prefix in [[], [('lsid', {})], [('help', True)]]:
                head = [('planCacheClear', first)] if field == 'planCacheClear' else [('planCacheClear', 'rows')]
                duplicates = [(field, second)] if field == 'planCacheClear' else [(field, first), (field, second)]
                tail = [] if field == '$db' else [('$db', 'plan_cache_metadata')]
                yield ['duplicate', field, str(first), str(second), str(prefix)], rawdoc([
                    *head, *prefix, *duplicates, *tail]).raw
    for outer, field, value in [('lsid', 'id', SID['id']),
            ('$clusterTime', 'clusterTime', Timestamp(1, 1)),
            ('$readPreference', 'mode', 'primary'), ('readConcern', 'level', 'local')]:
        for first, second in [(value, value), (None, value), (value, None),
                              ('bad', value), (value, 'bad')]:
            nested = rawdoc([(field, first), (field, second)])
            yield ['nested', outer, str(first), str(second)], rawdoc([
                ('planCacheClear', 'rows'), (outer, nested), ('$db', 'plan_cache_metadata')]).raw


def compare_requests(addresses, requests, observer=None):
    cases = list(requests())
    expected = None
    for address in reversed(addresses):
        actual, rows = [], []
        assert raw_command(address, 'plan_cache_metadata', {'insert': 'rows', 'documents': [{'_id': 1}]})['ok']
        try:
            for label, command in cases:
                row = {'case': label, 'command': command.hex()}
                rows.append(row)
                result = exchange(address, raw_message(command), row)
                actual.append(normalize(result))
                row['result'] = result
        finally:
            (observe if observer is None else observer)(rows, expected is None)
            raw_command(address, 'plan_cache_metadata', {'dropDatabase': 1})
        compare(actual, expected, [label for label, _ in cases])
        expected = actual
    return len(cases)


def plan_cache_deadline_validation(addresses, client):
    return compare_requests(addresses, deadline_requests)


def plan_cache_generic_metadata(addresses, client):
    return compare_requests(addresses, generic_requests)


def plan_cache_duplicate_fields(addresses, client):
    return compare_requests(addresses, duplicate_requests)
