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
        db=connection.date_trunc_option_probe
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

def date_trunc_options(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)

def option_values():
    return [None,False,True,0,1,Int64(1),1.5,Decimal128('NaN'),Decimal128('1'),DatetimeMS(0),
        Timestamp(1,1),ObjectId('800000000000000000000000'),Binary(b'a'),Regex('a'),Code('return 1'),
        [],[1,2],{}, {'a':1,'b':[True,None]},MinKey(),MaxKey(),'', 'UTC','utc','GMT','Z','+00',
        'America/New_York','UTC\0x','UTC\0',' UTC','UTC ','+05:30','+99:99','+005','bad-zone',
        'year','quarter','month','week','day','hour','minute','second','millisecond','Day','DAY','day\0','days','Sunday','SUN','monday','Mon','tue','Wednesday','thu','FRI','Saturday','mon\0',' monday','monday ']

def prior_scenarios():
    values=[DatetimeMS(1577923200000),None,True,None];options=option_values()
    for index,option,field,unit,mode,binding,first in product(range(4),range(len(options)),
        ['unit','timezone','startOfWeek'],['day','week'],['field','group','group_key'],
        ['field','constant','literal'],[0,101]):
        if field=='unit' and unit=='week':continue
        document={'_id':0,'option':options[option]}
        if index!=3:document['v']=values[index]
        value=({'$literal':values[index]} if index!=3 else '$missing') if binding=='literal' else '$v'
        args={'date':value,'unit':unit,field:'$option' if binding=='field' else {'$literal':options[option]}}
        yield [index,option,field,unit,mode,binding,first],document,{'$dateTrunc':args},mode,first


def scenarios():
    yield from prior_scenarios()
    dates=[DatetimeMS(1577923200000),DatetimeMS(-2**63),DatetimeMS(2**63-1),True,None]
    units=['week','day','bad',True,None]
    bins=[1,1.5,0,Int64(2**63-1),None]
    weeks=['mon','bad',True,None]
    for date,unit,bin_size,week,mode,first in product(range(5),range(5),range(5),range(4),['field','group','group_key'],[0,101]):
        document={'_id':0,'v':dates[date],'unit':units[unit],'bin':bins[bin_size],'week':weeks[week],'tz':''}
        expression={'$dateTrunc':{'date':'$v','unit':'$unit','binSize':'$bin','timezone':'$tz','startOfWeek':'$week'}}
        yield ['empty_timezone',date,unit,bin_size,week,mode,first],document,expression,mode,first
