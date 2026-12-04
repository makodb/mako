"""Atan2 non-finite operands, signs and raw BSON payloads."""
from itertools import product
from bson import BSON, Decimal128, Int64
from bulk_write_cases import raw_command

def values():
    import struct
    numbers=[struct.unpack('<d',bits.to_bytes(8,'little'))[0] for bits in
             [0,0x8000000000000000,0x3ff0000000000000,0xbff0000000000000,
              0x7ff8000000000001,0xfff8000000000002,0x7ff0000000000001,0xfff0000000000002]]
    decimals=[Decimal128(s) for s in ['0','-0','1','-1','Infinity','-Infinity']]
    for prefix,payload in product([0x7c,0x7e,0xfc,0xfe],[1,10**33-1]):
        decimals.append(Decimal128.from_bid(((prefix<<120)|payload).to_bytes(16,'little')))
    decimals.extend(Decimal128.from_bid(bits.to_bytes(16,'little')) for bits in
                    [0x60000000000000000000000000000001,0xe0000000000000000000000000000001])
    assert len(numbers+decimals)==24
    return numbers+decimals

def capture(address, client, rows=None):
    if rows is None:rows=[]
    operands=values();assert len(operands)==24
    with client(address) as connection:
        db=connection.atan2_signal_probe
        connection.drop_database(db.name)
        for left,right,mode,first in product(range(24),range(24),['field','literal','group','group_key'],[0,101]):
            document={'_id':0}
            document['v']=operands[left]
            document['b']=operands[right]
            db.samples.replace_one({'_id':0},document,upsert=True)
            args=['$v','$b']
            if mode=='literal':args=[{'$literal':operands[i]} for i in [left,right]]
            expression={'$atan2':args}
            pipeline=[{'$project':{'_id':0,'r':expression}}]
            if mode=='group':pipeline=[{'$group':{'_id':None,'r':{'$first':expression}}},{'$project':{'_id':0,'r':1}}]
            elif mode=='group_key':pipeline=[{'$group':{'_id':expression}},{'$project':{'_id':0,'r':'$_id'}}]
            command={'aggregate':'samples','pipeline':pipeline,'cursor':{'batchSize':first}}
            case=[left,right,mode,first]
            row = {'case': case, 'requests': [], 'replies': [], 'trace': []}
            rows.append(row)
            cursor_id = None
            cursor_collection = None
            for _ in range(30):
                row['requests'].append(BSON.encode(command).hex())
                reply = raw_command(address, db.name, command)
                row['replies'].append(reply.raw.hex())
                body = BSON(reply.raw).decode()
                if not body['ok']:
                    if body['code'] == 43:
                        assert cursor_id is not None and body['errmsg'] == f'cursor id {cursor_id} not found'
                        body['errmsg'] = 'cursor id <CURSOR_ID> not found'
                    row['trace'].append(['error', body])
                    if cursor_id is None or body['code'] == 43:
                        break
                else:
                    cursor = body['cursor']
                    cursor_id = cursor['id']
                    assert cursor['ns'].startswith(db.name + '.')
                    cursor_collection = cursor['ns'][len(db.name) + 1:]
                    row['trace'].append([bool(cursor_id), cursor['ns'],
                                         [BSON.encode(d).hex() for d in cursor.get('firstBatch', cursor.get('nextBatch'))]])
                    if not cursor_id:
                        break
                command = {'getMore': cursor_id, 'collection': cursor_collection,
                           'batchSize': max(first, 1)}
            else:
                raise AssertionError(('cursor did not exhaust', row['case']))
        connection.drop_database(db.name)
    return rows

def normalized(rows):
    return [row['trace'] for row in rows]


def observe(rows, reference):
    pass


def atan2_signals(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        observe(rows, expected is None)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
