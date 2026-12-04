"""Raw field names and paths retain byte identity across the command API."""
import struct
from itertools import product
from bson import BSON
from aggregate_cases import compare
from compression_cases import exchange
from legacy_bson_cases import normalize, string
from wire_bson_cases import rawdoc, element, fields, raw_message


def observe(rows, reference):
    """Retain original requests and complete response frames."""


def names():
    return [b'x', b'', b'\xff', b'\x80', b'a\xff', b'\xffz', b'\xc0\xaf',
            b'\xe2\x82', b'\xed\xa0\x80', b'\xef\xbf\xbd', b'\xc3\xa9',
            b'a.\xff', b'\xff.x', b'$\xff', b'\xff$', b'0\xff']


def integer(name, value):
    return element(16, struct.pack('<i', value), name)


def command(name, collection, db, **values):
    return fields({name: collection, '$db': db, **values})


def raw_field_names(addresses, client):
    expected=None
    for address in reversed(addresses):
        rows=[];actual=[]
        def request(label, message):
            row={'case':label};rows.append(row)
            result=exchange(address,message,row);row['result']=result;actual.append(normalize(result))
        try:
            with client(address) as setup:
                db='raw_field_names';setup.drop_database(db)
                for index,name in enumerate(names()):
                    collection='rows'+str(index)
                    value=integer(name,3)
                    document=rawdoc([fields({'_id':1}),value])
                    request([name.hex(),'comment'],raw_message(rawdoc([fields({'ping':1,'$db':'admin'}),element(3,rawdoc([value]),b'comment')])))
                    request([name.hex(),'insert'],raw_message(BSON.encode({'insert':collection,'$db':db}),sequence=(b'documents',[document])))
                    find=command('find',collection,db,batchSize=100,singleBatch=True)
                    request([name.hex(),'read'],raw_message(rawdoc([find])))
                    for shape in ['eq','gt','nested','expr']:
                        query=(rawdoc([value]) if shape=='eq' else
                            rawdoc([element(3,rawdoc([integer(b'$gt',1)]),name)]) if shape=='gt' else
                            rawdoc([element(3,rawdoc([value]),b'outer')]) if shape=='nested' else
                            rawdoc([element(3,rawdoc([element(4,rawdoc([element(2,string(b'$'+name),b'0'),integer(b'1',3)]),b'$eq')]),b'$expr')]))
                        request([name.hex(),'query',shape],raw_message(rawdoc([find,element(3,query,b'filter')])))
                    for direction in [-1,1]:
                        request([name.hex(),'sort',direction],raw_message(rawdoc([find,element(3,rawdoc([integer(name,direction)]),b'sort')])))
                    for include in [0,1]:
                        request([name.hex(),'projection',include],raw_message(rawdoc([find,element(3,rawdoc([integer(name,include)]),b'projection')])))
                    for op in ['$getField','$setField','$unsetField']:
                        args=rawdoc([element(3,rawdoc([element(2,string(name),b'$literal')]),b'field'),fields({'input':'$$ROOT'}),fields({'value':9}) if op=='$setField' else b''])
                        project=rawdoc([element(3,rawdoc([element(3,args,op.encode())]),b'r')])
                        pipeline=rawdoc([element(3,rawdoc([element(3,project,b'$project')]),b'0')])
                        request([name.hex(),op],raw_message(rawdoc([command('aggregate',collection,db,cursor={'batchSize':100}),element(4,pipeline,b'pipeline')])))
                    request([name.hex(),'objectToArray'],raw_message(BSON.encode({'aggregate':collection,'$db':db,'pipeline':[{'$project':{'r':{'$objectToArray':'$$ROOT'}}}],'cursor':{'batchSize':100}})))
                    for op in ['$set','$inc','$unset']:
                        change=rawdoc([element(3,rawdoc([integer(name,7 if op=='$set' else 1)]),op.encode())])
                        update=rawdoc([fields({'q':{'_id':1}}),element(3,change,b'u')])
                        request([name.hex(),'update',op],raw_message(BSON.encode({'update':collection,'$db':db}),sequence=(b'updates',[update])))
                        request([name.hex(),'after_update',op],raw_message(rawdoc([find])))
                    replacement=rawdoc([fields({'_id':1}),value,element(3,rawdoc([value]),b'outer')])
                    update=rawdoc([fields({'q':{'_id':1}}),element(3,replacement,b'u')])
                    request([name.hex(),'replace'],raw_message(BSON.encode({'update':collection,'$db':db}),sequence=(b'updates',[update])))
                    request([name.hex(),'after_replace'],raw_message(rawdoc([find])))
                    spec=rawdoc([fields({'name':'raw_name'}),element(3,rawdoc([integer(name,1)]),b'key')])
                    request([name.hex(),'index'],raw_message(rawdoc([command('createIndexes',collection,db),element(4,rawdoc([element(3,spec,b'0')]),b'indexes')])))
                    request([name.hex(),'index_query'],raw_message(rawdoc([find,element(3,rawdoc([value]),b'filter'),fields({'hint':'raw_name'})])))
                    request([name.hex(),'list_indexes'],raw_message(BSON.encode({'listIndexes':collection,'$db':db,'cursor':{'batchSize':100}})))
                    request([name.hex(),'ping_unknown'],raw_message(rawdoc([fields({'ping':1,'$db':'admin'}),value])))
                    request([name.hex(),'unknown_command'],raw_message(rawdoc([integer(name,1),fields({'$db':'admin'})])))
                setup.drop_database(db)
        finally:observe(rows,expected is None)
        compare(actual,expected,[row['case'] for row in rows]);expected=actual
    return len(rows)


def raw_field_name_identity(addresses, client):
    expected=None
    keys=[b'\xff',b'\x80',b'\xef\xbf\xbd',b'x',b'']
    for address in reversed(addresses):
        rows=[];actual=[]
        def request(label, message):
            row={'case':label};rows.append(row)
            result=exchange(address,message,row);row['result']=result;actual.append(normalize(result))
        try:
            with client(address) as setup:
                db='raw_field_name_identity';setup.drop_database(db)
                document=rawdoc([fields({'_id':1}),*(integer(key,i+10) for i,key in enumerate(keys))])
                request(['insert'],raw_message(BSON.encode({'insert':'rows','$db':db}),sequence=(b'documents',[document])))
                base=command('find','rows',db,batchSize=100,singleBatch=True)
                request(['read'],raw_message(rawdoc([base])))
                for key in keys:
                    for value in range(10,15):
                        request(['eq',key.hex(),value],raw_message(rawdoc([base,element(3,rawdoc([integer(key,value)]),b'filter')])))
                request(['objectToArray'],raw_message(BSON.encode({'aggregate':'rows','$db':db,'pipeline':[{'$project':{'r':{'$objectToArray':'$$ROOT'}}}],'cursor':{'batchSize':100}})))
                for name in keys:
                    for operand in [1,-1]:
                        payload=rawdoc([integer(name,operand)])
                        pipeline=rawdoc([element(3,rawdoc([element(3,payload,b'$sort')]),b'0')])
                        request(['sort',name.hex(),operand],raw_message(rawdoc([command('aggregate','rows',db,cursor={'batchSize':100}),element(4,pipeline,b'pipeline')])))
                setup.drop_database(db)
        finally:observe(rows,expected is None)
        compare(actual,expected,[row['case'] for row in rows]);expected=actual
    return len(rows)


def byte_document(document):
    """Encode byte keys and byte string values without decoding either."""
    output=[]
    for name,value in document.items():
        name=name if isinstance(name,bytes) else name.encode()
        if isinstance(value,bytes):
            output.append(element(2,string(value),name))
        elif isinstance(value,dict):
            output.append(element(3,byte_document(value),name))
        elif isinstance(value,list):
            output.append(element(4,byte_document({str(i):v for i,v in enumerate(value)}),name))
        else:
            encoded=fields({'v':value})
            assert encoded[1:3]==b'v\0'
            output.append(element(encoded[0],encoded[3:],name))
    return rawdoc(output)


def raw_field_name_paths(addresses, client):
    expected=None
    for address in reversed(addresses):
        rows=[];actual=[]
        def request(label,document):
            row={'case':label};rows.append(row)
            result=exchange(address,raw_message(byte_document(document)),row)
            row['result']=result;actual.append(normalize(result))
        try:
            with client(address) as setup:
                db='raw_field_name_paths';setup.drop_database(db)
                for index,name in enumerate([b'x',b'\xff',b'\x80',b'a\xff',b'\xffz',b'\xc0\xaf',b'\xef\xbf\xbd',b'\xc3\xa9']):
                    collection='rows'+str(index)
                    def send(label,verb,**values):
                        request([name.hex(),label],{verb:collection,'$db':db,**values})
                    send('insert','insert',documents=[{'_id':i,name:[i+5,i+6],'outer':{name:i+7},'arr':[{name:3-i},{name:4-i}],'values':[1,2]} for i in range(2)])
                    expressions={
                        'arrayToObject_pairs':{'$arrayToObject':{'$literal':[[name,7]]}},
                        'arrayToObject_objects':{'$arrayToObject':{'$literal':[{'k':name,'v':7}]}},
                        'let':{'$let':{'vars':{name:9},'in':b'$$'+name}},
                        'map':{'$map':{'input':'$values','as':name,'in':b'$$'+name}},
                        'filter':{'$filter':{'input':'$values','as':name,'cond':{'$gt':[b'$$'+name,1]}}},
                        'sortArray':{'$sortArray':{'input':'$arr','sortBy':{name:-1}}},
                        'nested_reference':b'$outer.'+name,
                    }
                    for label,expression in expressions.items():
                        send(label,'aggregate',pipeline=[{'$project':{'r':expression}}],cursor={'batchSize':100})
                    pipelines={
                        'unset_pipeline':[{'$unset':name}],
                        'unset_nested_pipeline':[{'$unset':b'outer.'+name}],
                        'unwind_short':[{'$unwind':b'$'+name}],
                        'unwind_index':[{'$unwind':{'path':b'$'+name,'includeArrayIndex':b'i.'+name}}],
                        'group_output':[{'$group':{'_id':None,name:{'$sum':1}}}],
                        'count_output':[{'$count':name}],
                        'command_let':[{'$project':{'r':b'$$'+name}}],
                    }
                    for label,pipeline in pipelines.items():
                        options={'let':{name:11}} if label=='command_let' else {}
                        send(label,'aggregate',pipeline=pipeline,cursor={'batchSize':100},**options)
                    for key in [name,b'outer.'+name]:
                        send(['distinct',key.hex()],'distinct',key=key)
                    send('nested_query','find',filter={b'outer.'+name:7},batchSize=100,singleBatch=True)
                    send('index','createIndexes',indexes=[{'key':{b'outer.'+name:1},'name':'nested_raw'}])
                    send('index_query','find',filter={b'outer.'+name:{'$gte':7}},sort={b'outer.'+name:-1},hint='nested_raw',batchSize=100,singleBatch=True)
                    send('rename','update',updates=[{'q':{'_id':0},'u':{'$rename':{b'outer.'+name:b'renamed.'+name}}}])
                    send('after_rename','find',filter={'_id':0},batchSize=100,singleBatch=True)
                    send('pipeline_update','update',updates=[{'q':{'_id':0},'u':[{'$set':{b'renamed.'+name:12}}]}])
                    send('after_pipeline_update','find',filter={'_id':0},batchSize=100,singleBatch=True)
                setup.drop_database(db)
        finally:observe(rows,expected is None)
        compare(actual,expected,[row['case'] for row in rows]);expected=actual
    return len(rows)
