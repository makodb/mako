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
        db=connection.date_diff_parser_probe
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

def date_diff_parser(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)

def arguments():
    from itertools import combinations,permutations
    base={'startDate':DatetimeMS(0),'endDate':DatetimeMS(86400000),'unit':'day'}
    yield from [None,True,1,'x',[],[1]]
    for length in range(4):
        for names in combinations(base,length):yield {name:base[name] for name in names}
    yield {**base,'unknown':1}
    yield {'unknown':{'$bad':1}}
    fields=['startDate','endDate','unit','timezone','startOfWeek']
    for left,right in combinations(fields,2):
        for reverse in [False,True]:
            pairs=[(left,{'$bad'+left:1}),(right,{'$bad'+right:1})]
            if reverse:pairs.reverse()
            args={key:value for key,value in base.items() if key not in [left,right]}
            args.update(pairs);yield args
    for names in permutations(fields):
        yield {name:{'$bad'+name:1} for name in names}
    for field in fields:
        for value in [None,True,1,1.5,[],{},'','day','week','MON','bad']:
            yield {**base,field:{'$literal':value}}
    for field in ['startDate','endDate','unit']:
        for value in [None,'$missing']:
            for bad in ['unit','timezone','startOfWeek']:
                if field!=bad:yield {**base,field:value,bad:'bad'}

def scenarios():
    for index,args in enumerate(arguments()):
        for mode,first in product(['field','group','group_key','facet'],[0,101]):
            yield [index,mode,first],{'_id':0},{'$dateDiff':args},mode,first
