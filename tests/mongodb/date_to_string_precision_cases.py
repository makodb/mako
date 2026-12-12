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
        db=connection.date_to_string_precision_probe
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

def date_to_string_precision(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)

def instants():
    from datetime import datetime,timezone
    return [(datetime(*date,tzinfo=timezone.utc),zone) for date,zone in [
        ((1918,3,31,7,0,0),'America/New_York'),((1918,10,27,6,0,0),'America/New_York'),
        ((1969,4,27,7,0,0),'America/New_York'),((1969,10,26,6,0,0),'America/New_York'),
        ((2024,3,10,7,0,0),'America/New_York'),((2024,11,3,6,0,0),'America/New_York'),
        ((1919,3,1,0,43,8),'Africa/Monrovia'),((1972,1,7,0,44,30),'Africa/Monrovia'),
        ((1985,12,31,18,30,0),'Asia/Kathmandu'),((2024,4,6,15,0,0),'Australia/Lord_Howe'),
        ((2024,10,5,15,30,0),'Australia/Lord_Howe'),((2011,12,30,10,0,0),'Pacific/Apia')]]
def scenarios():
    from datetime import datetime,timezone
    epoch=datetime(1970,1,1,tzinfo=timezone.utc);values=instants()
    for index,delta,mode,binding,first in product(range(len(values)),[-1001,-1000,-999,-1,0,1,999,1000,1001],['field','group','group_key'],['field','constant'],[0,101]):
        date,zone=values[index];duration=date-epoch;milliseconds=(duration.days*86400+duration.seconds)*1000+delta
        document={'_id':0,'v':DatetimeMS(milliseconds),'tz':zone}
        args={'date':'$v','timezone':'$tz' if binding=='field' else zone,'format':'%Y-%m-%dT%H:%M:%S.%L|%z|%Z'}
        yield [index,delta,mode,binding,first],document,{'$dateToString':args},mode,first
