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
        db=connection.date_from_string_boundary_probe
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

def date_from_string_boundaries(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)

def input_values():
    result=[]
    for center in [0,1,-1,9223372036854,-9223372036854,9223372036854775,-9223372036854775,9223372036854775807,-9223372036854775808]:
        for delta in [-2,-1,0,1,2]:
            seconds=center+delta
            result.append('@'+str(seconds))
            for fraction in ['000001','000999','001000','775000','775807','775808','999000','999999']:
                result.append('@'+str(seconds)+'.'+fraction)
    for year in ['0000','-0001','+010000','+100000','+292277','+294247','-290308','-292277','+999999','+1000000','+9999999999999999999']:
        for tail in ['-01-01T00:00:00Z','-12-31T23:59:59.999999Z']:
            result.append(year+tail)
    result.extend(['294247-01-10T04:00:54.775807Z','-290308-12-21T19:59:05.224192Z',
        '+294247-01-10T04:00:54.775807Z','-290308-12-21T19:59:05.224191Z',
        '@0.0000001','@-0.0000001','@1.123456789','@-1.123456789'])
    return list(dict.fromkeys(result))

def scenarios():
    values=input_values()
    for index,mode,binding,first,fallback in product(range(len(values)),['field','group','facet'],['field','literal'],[0,101],[False,True]):
        document={'_id':0,'v':values[index]}
        args={'dateString':'$v' if binding=='field' else {'$literal':values[index]}}
        if fallback:args['onError']='invalid-date'
        yield [index,mode,binding,first,fallback],document,{'$dateFromString':args},mode,first
