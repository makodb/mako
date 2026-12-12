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
        db=connection.hashed_index_numeric_probe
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

def hashed_index_numeric(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)

def input_values():
    from decimal import Decimal
    import math
    texts=[str(Decimal(i)/2) for i in range(-21,22)]
    texts += [str(Decimal(sign)*(Decimal(2)**power+Decimal(delta)/10))
        for sign,power,delta in product([-1,1],[31,53,63],[-15,-5,-1,0,1,5,15])]
    values=[]
    for value in dict.fromkeys(texts):values += [Decimal128(value),float(value)]
    values += [Decimal128(value) for value in ['sNaN','-NaN','-sNaN','0E+6111','-0E-6176','1E-6176','-1E-6176']]
    for base in [float(2**63),float(-(2**63)),0.5,-0.5,1.5,-1.5]:
        values += [math.nextafter(base,float('-inf')),math.nextafter(base,float('inf'))]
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
