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
        db=connection.date_arithmetic_timezone_probe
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

def date_arithmetic_timezones(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)


def dates_and_zones():
    from datetime import datetime,timezone
    transitions={
        'America/New_York':['1918-03-31T07:00:00','1969-10-26T06:00:00','2024-03-10T07:00:00','2024-11-03T06:00:00'],
        'Australia/Lord_Howe':['2024-04-06T15:00:00','2024-10-05T15:30:00'],
        'Pacific/Apia':['2011-12-30T10:00:00'],
        'Asia/Kathmandu':['1985-12-31T18:30:00'],
        'Africa/Monrovia':['1972-01-07T00:44:30'],
    }
    epoch=datetime(1970,1,1,tzinfo=timezone.utc)
    for zone,dates in transitions.items():
        for date in dates:
            delta=datetime.fromisoformat(date).replace(tzinfo=timezone.utc)-epoch
            center=delta.days*86400000+delta.seconds*1000
            for shift in [-1,0]:yield center+shift,zone
    for date,zone in [(-1,'UTC'),(-1001,'Etc/UTC'),(-1,'+05:30'),(-1,'-03:30'),(0,'+99:99'),(0,'-99:99')]:yield date,zone

def scenarios():
    values=list(dates_and_zones())
    for operator,index,unit,amount,mode,binding,first in product(
            ['$dateAdd','$dateSubtract'],range(len(values)),
            ['year','quarter','month','week','day','hour','minute','second','millisecond'],
            [-2,-1,0,1,2],['field','group','group_key'],['field','literal'],[0,101]):
        date,zone=values[index]
        document={'_id':0,'date':DatetimeMS(date),'amount':amount,'tz':zone}
        args={'startDate':'$date','unit':unit,'amount':'$amount','timezone':'$tz'}
        if binding=='literal':args={'startDate':DatetimeMS(date),'unit':unit,'amount':amount,'timezone':zone}
        yield [operator,index,unit,amount,mode,binding,first],document,{operator:args},mode,first
