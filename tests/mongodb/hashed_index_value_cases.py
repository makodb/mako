"""MongoDB hashed BSON expression reference cases."""
from itertools import product
from bson import BSON, Binary, Code, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from bson.codec_options import CodecOptions, DatetimeConversion
from bson.datetime_ms import DatetimeMS
from bulk_write_cases import raw_command
CODEC=CodecOptions(datetime_conversion=DatetimeConversion.DATETIME_AUTO, unicode_decode_error_handler="surrogateescape")

def observe(rows, reference):
    pass

def normalized(rows):
    return [row['trace'] for row in rows]

def capture(address, client, rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.hashed_index_value_probe
        connection.drop_database(db.name)
        for case,document,expression,mode,first in scenarios():
            db.samples.replace_one({'_id':0},document,upsert=True)
            project={'$project':{'_id':0,'r':expression}}
            pipeline=[project]
            if mode=='group':pipeline=[{'$group':{'_id':None,'r':{'$first':expression}}},{'$project':{'_id':0,'r':1}}]
            elif mode=='group_key':pipeline=[{'$group':{'_id':expression}},{'$project':{'_id':0,'r':'$_id'}}]
            elif mode=='facet':pipeline=[{'$facet':{'result':[project]}}]
            command={'aggregate':'samples','pipeline':pipeline,'cursor':{'batchSize':first}}
            row={'case':case,'requests':[],'replies':[],'trace':[]};rows.append(row)
            cursor_id=None
            for _ in range(30):
                row['requests'].append(BSON.encode(command).hex())
                reply=raw_command(address,db.name,command)
                row['replies'].append(reply.raw.hex());body=BSON(reply.raw).decode(CODEC)
                if not body['ok']:
                    if body['code']==43:
                        assert cursor_id is not None and body['errmsg']==f'cursor id {cursor_id} not found'
                        body['errmsg']='cursor id <CURSOR_ID> not found'
                    row['trace'].append(['error',body])
                    if cursor_id is None or body['code']==43:break
                else:
                    cursor=body['cursor'];cursor_id=cursor['id']
                    assert cursor['ns'].startswith(db.name+'.')
                    cursor_collection=cursor['ns'][len(db.name)+1:]
                    row['trace'].append([bool(cursor_id),cursor['ns'],[BSON.encode(d).hex() for d in cursor.get('firstBatch',cursor.get('nextBatch'))]])
                    if not cursor_id:break
                command={'getMore':cursor_id,'collection':cursor_collection,'batchSize':max(first,1)}
            else:raise AssertionError(('cursor did not exhaust',case))
        connection.drop_database(db.name)
    return rows

def hashed_index_values(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)

def input_values():
    values=[None,False,True,0,1,-1,Int64(0),Int64(1),Int64(-1),Int64(-(2**63)),Int64(2**63-1),
        0.0,-0.0,1.0,-1.0,1.5,-1.5,float('nan'),float('inf'),float('-inf'),
        float(2**63),float(-(2**63)),float(2**63-1024),float(-(2**63)-2048),1e300,-1e300,
        5e-324,-5e-324,Decimal128('NaN'),Decimal128('Infinity'),Decimal128('-Infinity'),
        Decimal128('0'),Decimal128('-0'),Decimal128('1'),Decimal128('1.9'),Decimal128('-1.9'),
        Decimal128('9223372036854775807'),Decimal128('9223372036854775808'),
        Decimal128('-9223372036854775808'),Decimal128('-9223372036854775809'),
        Decimal128('1E+6144'),Decimal128('-1E+6144'),Decimal128('1E-6176'),
        DatetimeMS(0),DatetimeMS(-1),DatetimeMS(-(2**63)),DatetimeMS(2**63-1),
        Timestamp(0,0),Timestamp(1,1),Timestamp(2**32-1,2**32-1),
        ObjectId('000000000000000000000000'),ObjectId('ffffffffffffffffffffffff'),
        Binary(b''),Binary(b'abc'),Binary(b'abc',128),Binary(bytes(range(16)),4),
        Regex('a'),Regex('a','im'),Code('return 1'),Code('return x',{'x':1}),
        [],[1,2],[2,1],{}, {'a':1,'b':2},{'b':2,'a':1},{'a':[1,{'b':2}]},
        MinKey(),MaxKey(),'', 'string to hash','abc','ABC','a\0b','é','𝄞']
    return values

def scenarios():
    values=input_values()
    for index,shape,mode,binding,first in product(range(len(values)+1),range(4),
        ['field','group','group_key','facet'],['field','literal'],[0,101]):
        document={'_id':0}
        if index<len(values):document['v']={'value':values[index]}
        value=('$v.value' if binding=='field' else {'$literal':values[index]}) if index<len(values) else '$missing'
        operand=[value,[value],{'a':value},{'z':1,'a':value}][shape]
        yield [index,shape,mode,binding,first],document,{'$toHashedIndexKey':operand},mode,first
