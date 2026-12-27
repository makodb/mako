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
        db=connection.date_from_string_value_probe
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

def date_from_string_values(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)

def input_values():
    return [None,False,True,0,1,Int64(1),1.5,Decimal128('NaN'),Decimal128('1'),DatetimeMS(0),
        Timestamp(1,1),ObjectId('800000000000000000000000'),Binary(b'a'),Regex('a'),Code('return 1'),
        [],[1,2],{}, {'a':1,'b':[True,None]},MinKey(),MaxKey(),
        '', ' ', 'x', '2020', '2020-01', '2020-01-02', '2020-1-2', '20-1-2', '2020/01/02',
        '01/02/2020','02.01.2020','2 January 2020','January 2, 2020','Jan 2 2020','2020-Jan-02',
        '20200102', '20200102T030405', '2020-002', '2020-W01-1', '2020-W53-7',
        '2020-01-02T03:04:05Z','2020-01-02T03:04:05.123Z','2020-01-02T03:04:05.123456Z',
        '2020-01-02T03:04:05.123456789Z','2020-01-02T03:04:05,123Z','2020-01-02T03:04:05.1Z',
        '2020-01-02t03:04:05z','2020-01-02 03:04:05','2020-01-02T03:04','2020-01-02T03',
        '2020-01-02 3:4:5','2020-01-02 03:04:05 PM', '2020-01-02T03:04:05+05:30',
        '2020-01-02T03:04:05-0330','2020-01-02T03:04:05+05','2020-01-02T03:04:05+99:99',
        '2020-01-02T03:04:05 UTC','2020-01-02T03:04:05 GMT','2020-01-02T03:04:05 EST',
        '2020-01-02T03:04:05 America/New_York','2020-01-02T03:04:05 BadZone',
        'Thu, 02 Jan 2020 03:04:05 GMT','Thursday January 2 2020 03:04:05',
        '2020-02-29','2019-02-29','2020-02-30','2020-00-01','2020-13-01','2020-01-00','2020-01-32',
        '2020-01-02T24:00:00Z','2020-01-02T24:00:01Z','2020-01-02T25:00:00Z',
        '2020-01-02T23:59:60Z','2020-01-02T23:60:00Z','2020-01-02T23:59:61Z',
        '0001-01-01','0000-01-01','9999-12-31','10000-01-01','-0001-01-01','+010000-01-01',
        '1969-12-31T23:59:59.999999Z','1970-01-01T00:00:00.000001Z',
        '2020-01-02\0','2020-01-02\0x','2020-01-02 rubbish',' 2020-01-02 ',
        '2020-01-02 +1 day','2020-01-02 next monday','2020-01-02 -1 month',
        '@0','@-1','@1609459200','2020-01-02T03:04:05+00:00Z',
        '٢٠٢٠-٠١-٠٢','２０２０-０１-０２','2020-01-02😀']

def scenarios():
    values=input_values()
    for index,mode,binding,first,fallback in product(range(len(values)+1),['field','group','group_key','facet'],['field','literal'],[0,101],['none','error','both']):
        document={'_id':0,'fallback':'fallback','nullResult':'null-result'}
        if index<len(values):document['v']=values[index]
        value=('$v' if binding=='field' else {'$literal':values[index]}) if index<len(values) else '$missing'
        args={'dateString':value}
        if fallback!='none':args['onError']='$fallback'
        if fallback=='both':args['onNull']='$nullResult'
        yield [index,mode,binding,first,fallback],document,{'$dateFromString':args},mode,first
