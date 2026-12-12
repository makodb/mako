"""Hashed-key evaluation and optimization boundaries."""
from itertools import product
from bson import BSON
from bson.codec_options import CodecOptions,DatetimeConversion
CODEC=CodecOptions(datetime_conversion=DatetimeConversion.DATETIME_AUTO,unicode_decode_error_handler="surrogateescape")
from bson.datetime_ms import DatetimeMS
from bulk_write_cases import raw_command

def expressions():
    from bson import Binary,Code,Decimal128,Int64,MaxKey,MinKey,ObjectId,Regex,Timestamp
    args=[{},[],None,True,False,0,1,Int64(1),1.5,float('nan'),float('inf'),Decimal128('1'),
        '', 'abc','$v','$$ROOT',[None],[1],[{},{}],{'a':1},{'$bad':1},{'$literal':{}},
        {'$divide':[1,0]},{'a.b':1},{'':1},Binary(b'x'),Code('x'),Code('x',{'x':1}),
        ObjectId('000000000000000000000001'),Regex('x'),Timestamp(1,2),MinKey(),MaxKey(),DatetimeMS(0)]
    result=[]
    for operand in args:
        random={'$rand':operand}
        bounds={'$let':{'vars':{'r':random},'in':{'$and':[
            {'$eq':[{'$type':'$$r'},'double']},{'$gte':['$$r',0]},{'$lt':['$$r',1]}]}}}
        result.extend([bounds,{'$cond':[False,random,True]},
            {'$cond':[True,True,random]}])
    return result

def capture(address, client, rows=None):
    if rows is None:rows=[]
    expressions_=expressions()
    with client(address) as connection:
        db=connection.random_parser_probe
        connection.drop_database(db.name);db.create_collection('empty')
        for value,index,mode,collection,first in product([DatetimeMS(1577923200000)],range(len(expressions_)),['field','projection','query','group','group_key'],['samples','empty'],[0,101]):
            db.samples.replace_one({'_id':0},{'_id':0,'v':value,'zero':0,'flag':True,'tz':'America/New_York','fmt':'%Y-%m-%d','fallback':{'reason':'bad'},'year':2020},upsert=True)
            expression=expressions_[index]
            pipeline=[{'$project':{'_id':0,'r':expression}}]
            if mode=='group':pipeline=[{'$group':{'_id':None,'r':{'$first':expression}}}]
            elif mode=='group_key':pipeline=[{'$group':{'_id':expression}}]
            command={'aggregate':collection,'pipeline':pipeline,'cursor':{'batchSize':first}}
            if mode=='projection':command={'find':collection,'filter':{},'projection':{'_id':0,'r':expression},'batchSize':first}
            elif mode=='query':command={'find':collection,'filter':{'$expr':expression},'projection':{'_id':1},'batchSize':first}
            case=[int(value) if isinstance(value,DatetimeMS) else value,index,mode,collection,first]
            row = {'case': case, 'requests': [], 'replies': [], 'trace': []}
            rows.append(row)
            cursor_id = None
            cursor_collection = None
            for _ in range(30):
                row['requests'].append(BSON.encode(command).hex())
                reply = raw_command(address, db.name, command)
                row['replies'].append(reply.raw.hex())
                body = BSON(reply.raw).decode(CODEC)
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


def random_parser(addresses, client):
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
