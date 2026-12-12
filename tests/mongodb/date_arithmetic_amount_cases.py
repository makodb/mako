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
        db=connection.date_arithmetic_amount_probe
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

def date_arithmetic_amounts(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)

def input_values():
    return [None,False,True,0,1,Int64(1),1.5,Decimal128('NaN'),Decimal128('1'),
        DatetimeMS(0),DatetimeMS(1),DatetimeMS(-1),DatetimeMS(-1001),DatetimeMS(951782400123),
        DatetimeMS(1609459199999),DatetimeMS(-62135596800000),DatetimeMS(-62167219200000),
        DatetimeMS(253402300799999),DatetimeMS(253402300800000),DatetimeMS(-(2**63)),DatetimeMS(2**63-1),
        Timestamp(0,0),Timestamp(1,1),Timestamp(2**31-1,1),Timestamp(2**31,1),Timestamp(2**32-1,1),
        ObjectId('000000000000000000000000'),ObjectId('7fffffff0000000000000000'),
        ObjectId('800000000000000000000000'),ObjectId('ffffffff0000000000000000'),
        Binary(b'a'),Regex('a'),Code('return 1'),[],[1,2],{}, {'a':1,'b':[True,None]},
        MinKey(),MaxKey(),'', '2020-01-02']

def amounts():
    import math
    return input_values()+[-1,Int64(-(2**63)),Int64(2**63-1),
        float(-(2**63)),float(2**63),math.nextafter(float(-(2**63)),-math.inf),
        math.nextafter(float(-(2**63)),math.inf),math.nextafter(float(2**63),-math.inf),
        float('inf'),float('-inf'),float('nan'),-0.0,
        Decimal128('-9223372036854775808'),Decimal128('9223372036854775807'),
        Decimal128('9223372036854775808'),Decimal128('-9223372036854775809'),
        Decimal128('1.000'),Decimal128('1.000000000000000000000000000001'),
        Decimal128('Infinity'),Decimal128('-Infinity'),Decimal128('-0')]

def numeric_scenarios():
    values=amounts()
    for operator,index,unit,mode,binding,first in product(
            ['$dateAdd','$dateSubtract'],range(len(values)+1),
            ['year','quarter','month','week','day','hour','minute','second','millisecond'],
            ['field','group','group_key'],['field','literal'],[0,101]):
        document={'_id':0,'date':DatetimeMS(1577923200123)}
        if index<len(values):document['v']=values[index]
        value=('$v' if binding=='field' else {'$literal':values[index]}) if index<len(values) else '$missing'
        args={'startDate':'$date','unit':unit,'amount':value}
        yield [operator,index,unit,mode,binding,first],document,{operator:args},mode,first

def negation_scenarios():
    from itertools import combinations
    divide={'$divide':[1,'$zero']};null={'$trim':{'input':None,'chars':'$fmt'}}
    choices=[None,'$nil','$missing',True,'$bad',divide,null]
    base={'startDate':'$date','unit':'$unit','amount':'$amount','timezone':'$tz'}
    variants=[];seen=set()
    def add(args):
        key=BSON.encode(args)
        if key not in seen:seen.add(key);variants.append(args)
    for field in ['startDate','unit','timezone']:
        for value in choices:add({**base,field:value})
    for left,right in combinations(['startDate','unit','timezone'],2):
        for a,b in product(['$nil',True,divide,null],repeat=2):add({**base,left:a,right:b})
    for operator,index,date_index,mode,binding,first in product(['$dateAdd','$dateSubtract'],range(len(variants)),range(2),['field','group','group_key'],['field','literal'],[0,101]):
        amount=DatetimeMS(-(2**63)+date_index)
        document={'_id':0,'date':DatetimeMS(1577923200123),'unit':'day','tz':'UTC','amount':amount,'nil':None,'bad':True,'zero':0,'fmt':'x'}
        args=variants[index].copy()
        if binding=='literal':args['amount']={'$literal':amount}
        yield ['negation',operator,index,date_index,mode,binding,first],document,{operator:args},mode,first

def previous_scenarios():
    yield from numeric_scenarios()
    yield from negation_scenarios()

def typed_scenarios():
    types=[True,0,'bad',[],{},['$x'],{'x':'$x'},
        {'$add':['$zero',1]},{'$eq':['$x',1]},{'$concat':['$text','x']},
        {'$trim':{'input':'$text'}},{'$type':'$x'},
        {'$convert':{'input':'$text','to':'string'}},{'$ifNull':['$date',None]}]
    types += [{name:['$x',1]} for name in ['$ne','$gt','$gte','$lt','$lte','$cmp']]
    types += [{'$and':['$x','$date']},{'$or':['$x','$date']},{'$not':['$x']},
        {'$isArray':'$x'},{'$isNumber':'$x'},
        {'$cond':['$x',True,False]},
        {'$switch':{'branches':[{'case':'$x','then':True}],'default':False}},
        {'$ifNull':['$x',True]}]
    for field,index,mode,binding,first in product(['startDate','unit','timezone'],range(len(types)),['field','group','group_key'],['field','literal'],[0,101]):
        document={'_id':0,'date':DatetimeMS(1577923200123),'unit':'day','tz':'UTC','amount':DatetimeMS(-(2**63)),'zero':0,'x':1,'text':'UTC'}
        args={'startDate':'$date','unit':'$unit','amount':'$amount','timezone':'$tz',field:types[index]}
        if binding=='literal':args['amount']={'$literal':document['amount']}
        yield ['typed',field,index,mode,binding,first],document,{'$dateSubtract':args},mode,first

def scenarios():
    yield from previous_scenarios()
    yield from typed_scenarios()
