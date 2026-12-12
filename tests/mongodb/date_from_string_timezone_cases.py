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
        db=connection.date_from_string_timezone_probe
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

def date_from_string_timezones(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)

def input_values():
    return ['2020-01-02','2020-01-02T03:04:05','2020-01-02T03:04:05Z',
        '2020-01-02T03:04:05+00:00','2020-01-02T03:04:05+05:30',
        '2020-01-02T03:04:05 UTC','2020-01-02T03:04:05 GMT',
        '2020-01-02T03:04:05 EST','2020-01-02T03:04:05 America/New_York',
        '2024-03-10T01:59:59','2024-03-10T02:00:00','2024-03-10T02:30:00','2024-03-10T03:00:00',
        '2024-11-03T01:00:00','2024-11-03T01:30:00','2024-11-03T02:00:00',
        '2024-10-06T02:15:00','2024-04-07T01:45:00','2011-12-30T12:00:00',
        '1972-01-07T00:00:00','0001-01-01','9999-12-31',None,True,'bad-date']

def zones():
    return [None,True,0,'','UTC','Etc/UTC','GMT','Z','+00','-00:00','+05:30','-0330',
        '+99:99','America/New_York','Australia/Lord_Howe','Pacific/Apia','Africa/Monrovia','Asia/Kathmandu','bad-zone']

def scenarios():
    values=input_values();options=zones()
    for index,option,mode,binding,first in product(range(len(values)),range(len(options)),['field','group','group_key'],['field','constant'],[0,101]):
        value=values[index];zone=options[option];document={'_id':0,'v':value,'tz':zone}
        args={'dateString':'$v','timezone':'$tz' if binding=='field' else {'$literal':zone}}
        yield [index,option,mode,binding,first],document,{'$dateFromString':args},mode,first
