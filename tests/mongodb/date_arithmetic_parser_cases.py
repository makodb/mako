"""MongoDB date addition and subtraction reference cases."""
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
        db=connection.date_arithmetic_parser_probe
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

def date_arithmetic_parser(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)

def arguments():
    base={'startDate':DatetimeMS(0),'unit':'day','amount':1}
    for value in [None,True,1,Int64(1),'x',[],[1],{}, {'timezone':'UTC'},
            {'startDate':DatetimeMS(0)}, {'unit':'day'}, {'amount':1},
            {'startDate':DatetimeMS(0),'unit':'day'}, {'startDate':DatetimeMS(0),'amount':1},
            {'unit':'day','amount':1}, {**base,'unknown':1}, {'unknown':{'$bad':1}}]:yield value
    fields=['startDate','unit','amount','timezone']
    for left_index in range(len(fields)):
        for right_index in range(left_index+1,len(fields)):
            left,right=fields[left_index],fields[right_index]
            for reverse in [False,True]:
                pairs=[(left,{'$bad'+left:1}),(right,{'$bad'+right:1})]
                if reverse:pairs.reverse()
                args={key:value for key,value in base.items() if key not in [left,right]}
                args.update(pairs);yield args
    for field in fields:
        for value in [None,True,1,1.5,[],{},'', 'day','Day','bad-zone']:
            yield {**base,field:{'$literal':value}}
    for field in ['startDate','unit','amount']:
        for value in [None,'$missing']:
            for bad_field in ['unit','timezone']:
                if field!=bad_field:yield {**base,field:value,bad_field:'bad'}

def scenarios():
    for operator in ['$dateAdd','$dateSubtract']:
        for index,args in enumerate(arguments()):
            for mode,first in product(['field','group','group_key','facet'],[0,101]):
                yield [operator,index,mode,first],{'_id':0},{operator:args},mode,first
