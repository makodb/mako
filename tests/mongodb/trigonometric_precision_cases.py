"""Trigonometric numeric types, decimal cohorts and executor contexts."""
from itertools import product
from bson import BSON, Decimal128, Int64
from bulk_write_cases import raw_command

def values():
    import random,struct
    result=[]
    for exponent,coefficient,negative in product([-6176,-34,0,6111], [0,1,10**33,10**34-1,10**34,2**113-1], [False,True]):
        bits=((exponent+6176)<<113)|coefficient|(int(negative)<<127)
        result.append(Decimal128.from_bid(bits.to_bytes(16,'little')))
    for prefix,payload in product([0x6000000000000000,0x6800000000000000,0x7000000000000000,0x7800000000000000], [0,1,2**64-1,2**100-1]):
        result.append(Decimal128.from_bid(((prefix<<64)|payload).to_bytes(16,'little')))
    for prefix,payload in product([0x7c,0x7e,0xfc,0xfe], [0,1,10**33-1,10**33,2**110-1]):
        result.append(Decimal128.from_bid(((prefix<<120)|payload).to_bytes(16,'little')))
    rng=random.Random(820261204)
    for _ in range(32):
        bits=(rng.randrange(12288)<<113)|rng.randrange(1,10**34)
        result.append(Decimal128.from_bid(bits.to_bytes(16,'little')))
    for offset in [-100,-10,-2,-1,0,1,2,10,100]:
        result.append(Decimal128(str(10**33+offset)+'e-33'))
    for _ in range(32):result.append(struct.unpack('<d',rng.getrandbits(64).to_bytes(8,'little'))[0])
    for bits in [0,1,0x8000000000000000,0x7ff0000000000000,0xfff0000000000000,0x7ff8000000000001,0x7ff0000000000001,0xfff0000000000001]:
        result.append(struct.unpack('<d',bits.to_bytes(8,'little'))[0])
    assert len(result)==165
    return result

def capture(address, client, rows=None):
    if rows is None:rows=[]
    operands=values();assert len(operands)==165
    with client(address) as connection:
        db=connection.trigonometric_precision_probe
        connection.drop_database(db.name)
        for index,operator,mode,first in product(range(165),range(16),['field','literal','group','group_key'],[0,101]):
            document={'_id':0,'zero':0,'flag':True}
            document['v']=operands[index]
            db.samples.replace_one({'_id':0},document,upsert=True)
            value={'$literal':operands[index]} if mode=='literal' else '$v'
            expression=([{name:value} for name in ['$acos', '$acosh', '$asin', '$asinh', '$atan', '$atanh', '$cos', '$cosh', '$sin', '$sinh', '$tan', '$tanh', '$degreesToRadians', '$radiansToDegrees']]+[{'$atan2':[value,2]},{'$atan2':[2,value]}])[operator]
            project={'$project':{'_id':0,'r':expression}}
            pipeline=[project]
            if mode=='group':pipeline=[{'$group':{'_id':None,'r':{'$first':expression}}},{'$project':{'_id':0,'r':1}}]
            elif mode=='group_key':pipeline=[{'$group':{'_id':expression}},{'$project':{'_id':0,'r':'$_id'}}]
            elif mode=='facet':pipeline=[{'$facet':{'result':[project]}}]
            command={'aggregate':'samples','pipeline':pipeline,'cursor':{'batchSize':first}}
            case=[index,operator,mode,first]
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


def trigonometric_precision(addresses, client):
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
