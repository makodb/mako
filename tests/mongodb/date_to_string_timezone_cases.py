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
        db=connection.date_to_string_timezone_probe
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

def date_to_string_timezones(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)

def dates():
    return [0,-1,-2208988800000,-1262304000000,63590400000,63593070000,1710053999999,1710054000000,
        1730613599999,1730613600000,1712415599999,1712415600000,1728142199999,1728142200000,
        1325239199999,1325239200000,-62167219200000,-62135596800000,253402300799999,253402300800000]
def zones():
    return [None,True,0,'','UTC','Etc/UTC','GMT','Etc/GMT','Z','+00','-00:00','+00:00','+05:30','-0330',
        '+99:99','America/New_York','Australia/Lord_Howe','Pacific/Apia','Africa/Monrovia','Asia/Kathmandu','bad-zone']
def scenarios():
    values=dates();options=zones()
    for index,option,fmt,mode,binding,first in product(range(len(values)),range(len(options)),[False,True],['field','group','group_key'],['field','constant'],[0,101]):
        document={'_id':0,'v':DatetimeMS(values[index]),'tz':options[option]}
        args={'date':'$v','timezone':'$tz' if binding=='field' else {'$literal':options[option]}}
        if fmt:args['format']='%Y-%m-%dT%H:%M:%S.%L|%z|%Z|%G|%V|%u|%w|%U|%j'
        yield [index,option,fmt,mode,binding,first],document,{'$dateToString':args},mode,first
