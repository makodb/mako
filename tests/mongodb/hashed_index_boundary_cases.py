"""MongoDB hashed BSON expression reference cases."""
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
        db=connection.hashed_index_boundary_probe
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

def hashed_index_boundaries(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)

def original_scenarios():
    cases=[]
    for depth in [0,1,198,199,200,201,202,256]:
        expression={'$reduce':{'input':{'$range':[0,depth]},'initialValue':1,'in':{'wrap':'$$value'}}}
        cases.append((['depth',depth],{'_id':0},expression))
    for count in [0,1,15,16,17,100,126]:
        expression={'$map':{'input':{'$range':[0,count]},'in':'$text'}}
        cases.append((['size',count],{'_id':0,'text':'x'*(1024*1024)},expression))
    for suffix in [0,14,15]:
        expression=['$text']*15+[{'$concat':['$text','x'*suffix]}]
        cases.append((['exact',suffix],{'_id':0,'text':'x'*1049590},expression))
    for (case,document,operand),mode,first in product(cases,['field','group','group_key'],[0,101]):
        yield [*case,mode,first],document,{'$toHashedIndexKey':operand},mode,first

def prior_scenarios():
    yield from original_scenarios()
    for count,mode,first in product([124,125,126,128],['field','group','group_key'],[0,101]):
        document={'_id':0,'chunk':['x'*(1024*1024)]}
        operand={'$concatArrays':['$chunk']*count}
        yield ['buffer',count,mode,first],document,{'$toHashedIndexKey':operand},mode,first

def before_pointer_scenarios():
    yield from prior_scenarios()
    text='x'*(1024*1024)
    values=[Binary(text.encode()),Code(text),Code(text,{'x':1}),Code('x',{'x':text}),{'x':text},[text]]
    for index,mode,first in product(range(len(values)),['field','group','group_key'],[0,101]):
        document={'_id':0,'chunk':[values[index]]}
        operand={'$concatArrays':['$chunk']*125}
        yield ['buffer_type',index,mode,first],document,{'$toHashedIndexKey':operand},mode,first

def before_cache_scenarios():
    yield from before_pointer_scenarios()
    from bson.raw_bson import RawBSONDocument
    import struct
    def document(elements):return struct.pack('<i',len(elements)+5)+elements+b'\0'
    for prefix,size,shape,count,mode,first in product([b'a',b'\xff'],[0,1024*1024],range(3),[1,16,125],['field','group','group_key'],[0,101]):
        namespace=prefix+b'\0'+b'x'*size
        payload=struct.pack('<i',len(namespace)+1)+namespace+b'\0'+bytes(range(12))
        kind=12
        if shape:
            scope=document(bytes([kind])+b'x\0'+payload)
            if shape==1:kind=3;payload=scope
            else:
                kind=15;code=struct.pack('<i',2)+b'x\0';payload=struct.pack('<i',4+len(code)+len(scope))+code+scope
        array=document(bytes([kind])+b'0\0'+payload)
        data=document(b'\x10_id\0'+struct.pack('<i',0)+b'\x04chunk\0'+array)
        row=RawBSONDocument(data,CODEC.with_options(document_class=RawBSONDocument))
        operand={'$concatArrays':['$chunk']*count}
        yield ['pointer',prefix.hex(),size,shape,count,mode,first],row,{'$toHashedIndexKey':operand},mode,first


def scenarios():
    yield from before_cache_scenarios()
    from bson.raw_bson import RawBSONDocument
    import struct
    def document(elements):return struct.pack('<i',len(elements)+5)+elements+b'\0'
    for prefix,size,index,mode,first in product([b'a',b'\xff'],[0,1024*1024],range(8),['field','group','group_key'],[0,101]):
        namespace=prefix+b'\0'+b'x'*size
        payload=struct.pack('<i',len(namespace)+1)+namespace+b'\0'+bytes(range(12))
        obj=document(b'\x0cx\0'+payload)
        data=document(b'\x10_id\0'+struct.pack('<i',0)+b'\x03obj\0'+obj)
        row=RawBSONDocument(data,CODEC.with_options(document_class=RawBSONDocument))
        operands=[
            '$obj',
            {'x':'$obj.x'},
            {'$let':{'vars':{'o':'$obj'},'in':{'$cond':[{'$eq':[{'$type':'$$o.x'},'dbPointer']},'$$o','$$o']}}},
            ['$obj','$obj.x','$obj'],
            {'$mergeObjects':['$obj',{'y':1}]},
            {'$arrayToObject':{'$objectToArray':'$obj'}},
            {'wrapped':'$obj'},
            '$obj.x',
        ]
        yield ['cache',prefix.hex(),size,index,mode,first],row,{'$toHashedIndexKey':operands[index]},mode,first
