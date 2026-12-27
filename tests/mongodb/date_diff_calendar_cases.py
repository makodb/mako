"""MongoDB date difference input types and calendar units."""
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
        db=connection.date_diff_calendar_probe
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

def date_diff_calendars(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
def dates():
    from datetime import datetime,timezone
    values=['1969-12-31T23:59:59.999','1999-12-31T12:30:45.123','2000-01-31T12:30:45.123',
        '2000-02-29T12:30:45.123','2000-03-31T12:30:45.123','2000-04-30T12:30:45.123',
        '2020-02-29T12:30:45.123','2021-01-31T12:30:45.123','2021-02-28T12:30:45.123',
        '2021-08-31T12:30:45.123','2021-12-31T12:30:45.123','2024-02-29T12:30:45.123']
    epoch=datetime(1970,1,1,tzinfo=timezone.utc)
    for value in values:
        delta=datetime.fromisoformat(value).replace(tzinfo=timezone.utc)-epoch
        yield delta.days*86400000+delta.seconds*1000+delta.microseconds//1000

def scenarios():
    values=list(dates())+[-(2**63),2**63-1]
    for left,right,unit,mode,binding,first in product(range(len(values)),range(len(values)),
        ['year','quarter','month','week','day','hour','minute','second','millisecond'],
        ['field','group','group_key'],['field','literal'],[0,101]):
        document={'_id':0,'a':DatetimeMS(values[left]),'b':DatetimeMS(values[right])}
        args={'startDate':'$a','endDate':'$b','unit':unit}
        if binding=='literal':args={'startDate':DatetimeMS(values[left]),'endDate':DatetimeMS(values[right]),'unit':unit}
        yield [left,right,unit,mode,binding,first],document,{'$dateDiff':args},mode,first
