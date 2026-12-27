"""Plan-cache namespace validation and its order relative to command options."""
from itertools import product
from bson import Binary, Int64
from plan_cache_metadata_cases import compare_requests
from transaction_generic_cases import rawdoc


def observe(rows, reference):
    pass


def requests():
    names = ['', '.', 'a.b', 'a\0b', 'a/b', 'a\\b', 'a"b', 'a b', '$', 'a$b',
             'a\tb', 'a\nb', 'a\rb', 'admin', 'local', 'config',
             'x' * 63, 'x' * 64, 'é' * 31, 'é' * 32]
    extras = [[], [('help', True)], [('query', None)], [('lsid', {})],
              [('maxTimeMS', -1)], [('readConcern', {'level': 'majority'})],
              [('help', 'bad')], [('readConcern', 1)], [('writeConcern', {})],
              [('apiVersion', '2')], [('apiVersion', '1'), ('apiStrict', True)],
              [('lsid', {'id': Binary(bytes([216]) * 16, 4)}), ('txnNumber', Int64(1))],
              [('txnNumber', Int64(1))], [('autocommit', False)],
              [('startTransaction', True)], [('apiStrict', True)],
              [('$readPreference', {'mode': 'bad'})], [('comment', {'example': 1})]]
    for db, extra in product(names, extras):
        yield ['database', db, str(extra)], rawdoc([
            ('planCacheClear', 'rows'), *extra, ('$db', db)]).raw
    names = ['', '.', '..', '.a', 'a.', 'a..b', 'a\0b', 'a/b', 'a\\b', 'a"b',
             'a b', '$', '$cmd', '$cmd.sys.inprog', 'a$b', 'system.foo',
             'system.profile', 'system.views', 'system.buckets.rows', 'rows',
             'x' * 119, 'x' * 120, 'x' * 235, 'x' * 236, 'x' * 255,
             'x' * 256, 'x' * 1100, 'é' * 120, 'a\tb', 'a\nb', '.\0a', '..\0', '\0.']
    for coll, extra in product(names, extras):
        yield ['collection', coll, str(extra)], rawdoc([
            ('planCacheClear', coll), *extra, ('$db', 'plan_cache_metadata')]).raw
    for db, coll, extra in product(['', 'a b', 'a.b'], ['', '.', None], extras):
        yield ['phase', db, coll, str(extra)], rawdoc([
            ('planCacheClear', coll), *extra, ('$db', db)]).raw


def plan_cache_namespace_cases(addresses, client):
    return compare_requests(addresses, requests, observe)
