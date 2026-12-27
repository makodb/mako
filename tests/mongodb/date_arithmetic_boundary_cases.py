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
        db=connection.date_arithmetic_boundary_probe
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

def date_arithmetic_boundaries(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)


def cases():
    units=['year','quarter','month','week','day','hour','minute','second']
    max_days=(2**64-1)//86400000+1;max_years=max_days//365+1
    limits=[max_years,max_years*4,max_years*12,max_days//7,max_days,max_days*24,max_days*24*60,max_days*24*3600]
    for unit,limit in zip(units,limits):
        for amount in [-limit-1,-limit,-limit+1,limit-1,limit,limit+1]:
            yield 0,unit,Int64(amount)
    for date in [-(2**63),-(2**63)+1,-1001,-1000,-999,-1,0,1,999,1000,1001,2**63-2,2**63-1]:
        for amount in [-(2**63),-1001,-1000,-1,0,1,1000,1001,2**63-1]:
            yield date,'millisecond',Int64(amount)
        for unit in ['second','day','year']:
            for amount in [-1,0,1]:yield date,unit,amount

def scenarios():
    for operator in ['$dateAdd','$dateSubtract']:
        for index,(date,unit,amount) in enumerate(cases()):
            for mode,binding,first in product(['field','group','group_key'],['field','literal'],[0,101]):
                document={'_id':0,'date':DatetimeMS(date),'amount':amount}
                args={'startDate':'$date','unit':unit,'amount':'$amount'}
                if binding=='literal':args={'startDate':DatetimeMS(date),'unit':unit,'amount':amount}
                yield [operator,index,mode,binding,first],document,{operator:args},mode,first
