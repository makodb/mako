"""Date construction at signed BSON duration boundaries."""
from itertools import product
from bson import BSON, Int64
from bson.codec_options import CodecOptions, DatetimeConversion
from bulk_write_cases import raw_command

def operands():
    result=[]
    zones=['UTC','America/New_York','+14:00','-12:00','+99:99']
    for year,base in [(1970,0),(2020,1577836800000),(1,-62135596800000),(9999,253370764800000)]:
        for limit,ds,dm,zone in product([-2**63,2**63-1],[-1,0,1],[-1,0,1],zones):
            second,ms=divmod(limit-base,1000)
            result.append({'year':year,'second':Int64(second+ds),'millisecond':Int64(ms+dm),'timezone':zone})
    bound=(2**63-1)//1000
    for sign,delta,target,zone in product([-1,1],[-1,0,1],[0,-2**63,2**63-1],zones):
        ms=sign*bound+delta
        second=(target-ms)//1000
        result.append({'year':1970,'second':Int64(second),'millisecond':Int64(ms),'timezone':zone})
    assert len(result)==450
    return result

def capture(address, client, rows=None):
    if rows is None:rows=[]
    args=operands()
    with client(address) as connection:
        db=connection.date_from_parts_boundary_probe
        connection.drop_database(db.name)
        for index,mode,first in product(range(len(args)),['field','literal','group','group_key'],[0,101]):
            arg=args[index]
            db.samples.replace_one({'_id':0},{'_id':0,**arg},upsert=True)
            argument={key:{'$literal':value} if mode=='literal' else '$'+key for key,value in arg.items()}
            expression={'$dateFromParts':argument}
            pipeline=[{'$project':{'_id':0,'r':expression}}]
            if mode=='group':pipeline=[{'$group':{'_id':None,'r':{'$first':expression}}},{'$project':{'_id':0,'r':1}}]
            elif mode=='group_key':pipeline=[{'$group':{'_id':expression}},{'$project':{'_id':0,'r':'$_id'}}]
            command={'aggregate':'samples','pipeline':pipeline,'cursor':{'batchSize':first}}
            case=[index,mode,first]
            row = {'case': case, 'requests': [], 'replies': [], 'trace': []}
            rows.append(row)
            cursor_id = None
            cursor_collection = None
            for _ in range(30):
                row['requests'].append(BSON.encode(command).hex())
                reply = raw_command(address, db.name, command)
                row['replies'].append(reply.raw.hex())
                body = BSON(reply.raw).decode(CodecOptions(datetime_conversion=DatetimeConversion.DATETIME_AUTO))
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


def date_from_parts_boundaries(addresses, client):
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
