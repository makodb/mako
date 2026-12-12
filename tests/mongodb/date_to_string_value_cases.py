"""MongoDB date string value reference cases."""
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
        db=connection.date_to_string_value_probe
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

def date_to_string_values(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)

def input_values():
    return [None,False,True,0,1,Int64(1),1.5,Decimal128('NaN'),Decimal128('1'),
        DatetimeMS(0),DatetimeMS(1),DatetimeMS(-1),DatetimeMS(-1001),DatetimeMS(951782400123),
        DatetimeMS(1609459199999),DatetimeMS(-62135596800000),DatetimeMS(-62167219200000),
        DatetimeMS(253402300799999),DatetimeMS(253402300800000),DatetimeMS(-(2**63)),DatetimeMS(2**63-1),
        Timestamp(0,0),Timestamp(1,1),Timestamp(2**31-1,1),Timestamp(2**31,1),Timestamp(2**32-1,1),
        ObjectId('000000000000000000000000'),ObjectId('7fffffff0000000000000000'),
        ObjectId('800000000000000000000000'),ObjectId('ffffffff0000000000000000'),
        Binary(b'a'),Regex('a'),Code('return 1'),[],[1,2],{}, {'a':1,'b':[True,None]},
        MinKey(),MaxKey(),'', '2020-01-02']

def formats():
    return [None,'%Y-%m-%d','%Y|%m|%d|%H|%M|%S|%L|%j|%w|%U|%G|%V|%u|%z|%Z|%b|%B|%%','', 'literal','%Y']

def scenarios():
    values=input_values();fmts=formats()
    for index,fmt_index,mode,binding,first,fallback in product(range(len(values)+1),range(len(fmts)),['field','group','group_key','facet'],['field','literal'],[0,101],[False,True]):
        document={'_id':0,'fallback':'missing-date'}
        if index<len(values):document['v']=values[index]
        value=('$v' if binding=='field' else {'$literal':values[index]}) if index<len(values) else '$missing'
        # MongoDB assigns the current time to a top-level zero timestamp.
        # Nested values retain their bytes, allowing deterministic field reads.
        if index<len(values) and values[index]==Timestamp(0,0):
            document['v']={'value':values[index]}
            if binding=='field':value='$v.value'
        args={'date':value}
        if fmts[fmt_index] is not None:args['format']={'$literal':fmts[fmt_index]}
        if fallback:args['onNull']='$fallback'
        yield [index,fmt_index,mode,binding,first,fallback],document,{'$dateToString':args},mode,first
