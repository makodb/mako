"""Legacy byte payloads through storage, matching and expression evaluation."""
import struct
from itertools import product
from bson import BSON
from aggregate_cases import compare
from compression_cases import exchange
from wire_bson_cases import rawdoc, element, fields, raw_message


def observe(rows, reference):
    """Retain all original wire messages and response bytes."""


def normalize(result):
    """Ignore protocol envelope field order; preserve user BSON byte-for-byte.

    Only the reply and cursor wrapper are unordered here. Batch arrays and
    their documents remain opaque original bytes, including legacy encodings.
    """
    def wrapper(encoded, cursor=False):
        data=bytes.fromhex(encoded) if isinstance(encoded,str) else encoded
        assert struct.unpack('<i',data[:4])[0]==len(data) and data[-1:]==b'\0'
        offset=4;output={}
        while offset<len(data)-1:
            kind=data[offset];end=data.index(0,offset+1);key=data[offset+1:end];start=end+1
            if kind in [1,9,17,18]:size=8
            elif kind==16:size=4
            elif kind==8:size=1
            elif kind in [2,13,14]:size=4+struct.unpack('<i',data[start:start+4])[0]
            elif kind in [3,4]:size=struct.unpack('<i',data[start:start+4])[0]
            elif kind in [6,10,127,255]:size=0
            else:raise AssertionError(('unexpected reply wrapper type',kind,key))
            payload=data[start:start+size];assert len(payload)==size and key not in output
            output[key.hex()]=[kind,wrapper(payload,True) if not cursor and key==b'cursor' and kind==3 else payload.hex()]
            offset=start+size
        assert offset==len(data)-1
        return output
    return {**result,'replies':[{**reply,'reply':wrapper(reply['reply'])} for reply in result['replies']]}


def string(data):
    return struct.pack('<i',len(data)+1)+data+b'\0'


def values():
    scope=string(b'\xff')+BSON.encode({})
    return [('javascript',13,string(b'\xff')),('symbol',14,string(b'\xff')),
            ('regex_pattern',11,b'\xff\0i\0'),('regex_options',11,b'x\0\xff\0'),
            ('old_binary_empty',5,struct.pack('<iB',0,2)),
            ('old_binary_one',5,struct.pack('<iB',1,2)+b'\0'),
            ('old_binary_bad_inner',5,struct.pack('<iB',4,2)+b'ABCD'),
            ('scope_code',15,struct.pack('<i',len(scope)+4)+scope),
            ('dbpointer_namespace',12,string(b'\xff')+b'\0'*12)]


def extended_values():
    scope=string(b'x')+BSON.encode({})
    return values()+[('javascript_valid',13,string(b'x')),('symbol_valid',14,string(b'x')),
                     ('regex_valid',11,b'x\0i\0'),('old_binary_valid',5,struct.pack('<iB',4,2)+b'\0'*4),
                     ('scope_valid',15,struct.pack('<i',len(scope)+4)+scope),
                     ('dbpointer_valid',12,string(b'x')+b'\0'*12),
                     ('string_raw',2,string(b'\xff')),('string_valid',2,string(b'x'))]


def legacy_bson_storage(addresses, client):
    expected=None
    for address in reversed(addresses):
        rows=[];actual=[]
        def request(label,data):
            row={'case':label};rows.append(row)
            result=exchange(address,data,row);row['result']=result;actual.append(normalize(result))
        try:
            with client(address) as setup:
                db='legacy_bson_storage';setup.drop_database(db)
                for index,(name,kind,payload) in enumerate(values()):
                    request([name,'comment'],raw_message(rawdoc([fields({'ping':1,'$db':'admin'}),element(kind,payload,b'comment')])))
                    collection='rows'+str(index)
                    document=rawdoc([fields({'_id':1}),element(kind,payload,b'value')])
                    request([name,'insert'],raw_message(BSON.encode({'insert':collection,'$db':db}),sequence=(b'documents',[document])))
                    request([name,'find_insert'],raw_message(BSON.encode({'find':collection,'$db':db,'filter':{'_id':1},'limit':1,'singleBatch':True})))
                    updated=collection+'_update';setup[db][updated].insert_one({'_id':1})
                    update=rawdoc([fields({'q':{'_id':1}}),element(3,rawdoc([element(3,rawdoc([element(kind,payload,b'value')]),b'$set')]),b'u')])
                    request([name,'update'],raw_message(BSON.encode({'update':updated,'$db':db}),sequence=(b'updates',[update])))
                    request([name,'find_update'],raw_message(BSON.encode({'find':updated,'$db':db,'filter':{'_id':1},'limit':1,'singleBatch':True})))
                setup.drop_database(db)
        finally:observe(rows,expected is None)
        compare(actual,expected,[row['case'] for row in rows]);expected=actual
    return len(values())*5


def legacy_bson_queries(addresses, client):
    expected=None;variants=extended_values()
    for address in reversed(addresses):
        rows=[];actual=[]
        def request(label,data):
            row={'case':label};rows.append(row)
            result=exchange(address,data,row);row['result']=result;actual.append(normalize(result))
        try:
            with client(address) as setup:
                db='legacy_bson_queries';setup.drop_database(db)
                documents=[rawdoc([fields({'_id':i}),element(kind,payload,b'value')]) for i,(_,kind,payload) in enumerate(variants)]
                request(['setup'],raw_message(BSON.encode({'insert':'rows','$db':db}),sequence=(b'documents',documents)))
                for (name,kind,payload),op in product(variants,['$eq','$lt','$lte','$gt','$gte','$in']):
                    value=element(kind,payload,op.encode()) if op!='$in' else element(4,rawdoc([element(kind,payload,b'0')]),b'$in')
                    query=rawdoc([element(3,rawdoc([value]),b'value')])
                    body=rawdoc([fields({'find':'rows','$db':db,'projection':{'_id':1},'sort':{'_id':1},'batchSize':100,'singleBatch':True}),element(3,query,b'filter')])
                    request([name,op],raw_message(body))
                for direction in [1,-1]:
                    request(['sort',direction],raw_message(BSON.encode({'find':'rows','$db':db,'projection':{'_id':1},'sort':{'value':direction,'_id':1},'batchSize':100,'singleBatch':True})))
                setup.drop_database(db)
        finally:observe(rows,expected is None)
        compare(actual,expected,[row['case'] for row in rows]);expected=actual
    return 1+len(variants)*6+2


def legacy_bson_expressions(addresses, client):
    expected=None;variants=extended_values()
    for address in reversed(addresses):
        rows=[];actual=[]
        def request(label,data):
            row={'case':label};rows.append(row)
            result=exchange(address,data,row);row['result']=result;actual.append(normalize(result))
        try:
            with client(address) as setup:
                db='legacy_bson_expressions';setup.drop_database(db)
                documents=[rawdoc([fields({'_id':i}),element(kind,payload,b'value')]) for i,(_,kind,payload) in enumerate(variants)]
                request(['setup'],raw_message(BSON.encode({'insert':'rows','$db':db}),sequence=(b'documents',documents)))
                for index,(name,_,_) in enumerate(variants):
                    for project in [{'value':1},{'value':1,'type':{'$type':'$value'},'size':{'$bsonSize':'$$ROOT'}},{'value':{'$literal':1},'size':{'$binarySize':'$value'}}]:
                        request([name,'project',project],raw_message(BSON.encode({'aggregate':'rows','$db':db,'pipeline':[{'$match':{'_id':index}},{'$project':project}],'cursor':{'batchSize':100}})))
                for name,kind,payload in variants:
                    literal=rawdoc([element(kind,payload,b'$literal')])
                    arguments=rawdoc([fields({'0':'$value'}),element(3,literal,b'1')])
                    project=rawdoc([element(3,rawdoc([element(4,arguments,b'$cmp')]),b'cmp')])
                    pipeline=rawdoc([element(3,rawdoc([element(3,project,b'$project')]),b'0'),fields({'1':{'$sort':{'_id':1}}})])
                    command=rawdoc([fields({'aggregate':'rows','$db':db}),element(4,pipeline,b'pipeline'),fields({'cursor':{'batchSize':100}})])
                    request([name,'cmp'],raw_message(command))
                setup.drop_database(db)
        finally:observe(rows,expected is None)
        compare(actual,expected,[row['case'] for row in rows]);expected=actual
    return 1+len(variants)*4


def regex_messages():
    patterns=[b'',b'x',b'(',b'[',b'\\x{110000}',b'\xff',b'\x80',b'\xc0\x80',b'\xc2',
              b'\xe2\x82',b'\xe0\x80\x80',b'\xed\xa0\x80',b'\xf4\x90\x80\x80',
              b'\xf5\x80\x80\x80',b'\xf8\x80\x80\x80\x80',b'\xfc\x80\x80\x80\x80\x80',b'\xfe']
    options=[b'',b'i',b'ii',b'z',b'\xff',b'\xc3\xa9']
    cases=[]
    for pattern,flags,form in product(patterns,options,['direct','eq','regex','string','in','not','expression_regex','expression_string']):
        payload=pattern+b'\0'+flags+b'\0'
        if form.startswith('expression_'):
            kind=11 if form=='expression_regex' else 2
            data=payload if kind==11 else string(pattern)
            literal=rawdoc([element(kind,data,b'$literal')])
            arguments=rawdoc([fields({'input':'xyz'}),element(3,literal,b'regex'),element(2,string(flags),b'options')])
            projection=rawdoc([element(3,rawdoc([element(3,arguments,b'$regexMatch')]),b'match')])
            pipeline=rawdoc([element(3,rawdoc([element(3,projection,b'$project')]),b'0')])
            body=rawdoc([fields({'aggregate':'rows','$db':'legacy_bson_regexes'}),element(4,pipeline,b'pipeline'),fields({'cursor':{'batchSize':100}})])
        else:
            if form=='direct':query=rawdoc([element(11,payload,b'value')])
            else:
                value=element(11,payload,{'eq':b'$eq','regex':b'$regex','not':b'$not'}.get(form,b'$in'))
                if form=='string':value=element(2,string(pattern),b'$regex')+element(2,string(flags),b'$options')
                if form=='in':value=element(4,rawdoc([element(11,payload,b'0')]),b'$in')
                query=rawdoc([element(3,rawdoc([value]),b'value')])
            body=rawdoc([fields({'find':'rows','$db':'legacy_bson_regexes','batchSize':100,'singleBatch':True}),element(3,query,b'filter')])
        cases.append(([pattern.hex(),flags.hex(),form],raw_message(body)))
    return cases


def legacy_bson_regexes(addresses, client):
    cases=regex_messages();expected=None
    for address in reversed(addresses):
        rows=[];actual=[]
        try:
            with client(address) as setup:
                setup.drop_database('legacy_bson_regexes');setup.legacy_bson_regexes.rows.insert_one({'_id':1,'value':'xyz'})
                for label,data in cases:
                    row={'case':label};rows.append(row)
                    result=exchange(address,data,row);row['result']=result;actual.append(normalize(result))
                setup.drop_database('legacy_bson_regexes')
        finally:observe(rows,expected is None)
        compare(actual,expected,[label for label,_ in cases]);expected=actual
    return len(cases)


def legacy_bson_regex_expressions(addresses, client):
    """Constant and stored raw regexes in classic and native aggregation."""
    patterns=[b'x',b'(',b'\xff',b'\xc2',b'\xed\xa0\x80']
    flags=[b'',b'i',b'z',b'\xff']
    variants=list(product(patterns,flags,[2,11]));expected=None
    for address in reversed(addresses):
        rows=[];actual=[]
        def request(label,body):
            row={'case':label};rows.append(row)
            result=exchange(address,body,row);row['result']=result;actual.append(normalize(result))
        try:
            with client(address) as setup:
                db='legacy_bson_regex_expressions';setup.drop_database(db)
                for index,(pattern,options,kind) in enumerate(variants):
                    payload=string(pattern) if kind==2 else pattern+b'\0'+options+b'\0'
                    setup[db].rows.delete_many({})
                    document=rawdoc([fields({'_id':index,'input':'xyz'}),
                        element(kind,payload,b'value'),element(2,string(options),b'flags')])
                    request(['setup',index],raw_message(BSON.encode({'insert':'rows','$db':db}),sequence=(b'documents',[document])))
                    for operator,binding,mode,option in product(
                            ['$regexMatch','$regexFind','$regexFindAll'],['constant','field'],
                            ['project','group','classic'],['absent','null','literal','field']):
                        pattern_field=(fields({'regex':'$value'}) if binding=='field' else
                            element(3,rawdoc([element(kind,payload,b'$literal')]),b'regex'))
                        option_field=(b'' if option=='absent' else fields({'options':None}) if option=='null'
                            else fields({'options':'$flags'}) if option=='field'
                            else element(2,string(options),b'options'))
                        arguments=rawdoc([fields({'input':'$input'}),pattern_field,option_field])
                        expression=rawdoc([element(3,arguments,operator.encode())])
                        if mode=='project':stage=rawdoc([element(3,rawdoc([element(3,expression,b'r')]),b'$project')])
                        else:
                            first=rawdoc([element(3,expression,b'$first')])
                            stage=rawdoc([element(3,rawdoc([fields({'_id':None}),element(3,first,b'r')]),b'$group')])
                        stages=[]
                        if mode=='classic':stages.append(fields({'0':{'$set':{'unused':1}}}))
                        stages.append(element(3,stage,str(len(stages)).encode()))
                        body=rawdoc([fields({'aggregate':'rows','$db':db}),element(4,rawdoc(stages),b'pipeline'),fields({'cursor':{'batchSize':100}})])
                        request([pattern.hex(),options.hex(),kind,operator,binding,mode,option],raw_message(body))
                setup.drop_database(db)
        finally:observe(rows,expected is None)
        compare(actual,expected,[row['case'] for row in rows]);expected=actual
    return len(variants)*(1+3*2*3*4)


def legacy_bson_indexes(addresses, client):
    variants=extended_values();expected=None
    for address in reversed(addresses):
        rows=[];actual=[]
        def request(label,data):
            row={'case':label};rows.append(row)
            result=exchange(address,data,row);row['result']=result;actual.append(normalize(result))
        try:
            with client(address) as setup:
                db='legacy_bson_indexes';setup.drop_database(db)
                documents=[rawdoc([fields({'_id':i}),element(kind,payload,b'value')]) for i,(_,kind,payload) in enumerate(variants)]
                request(['setup'],raw_message(BSON.encode({'insert':'rows','$db':db}),sequence=(b'documents',documents)))
                request(['build'],raw_message(BSON.encode({'createIndexes':'rows','$db':db,'indexes':[{'name':'value','key':{'value':1}},{'name':'compound','key':{'value':-1,'_id':1},'unique':True}]})))
                for name,kind,payload in variants:
                    query=rawdoc([element(3,rawdoc([element(kind,payload,b'$eq')]),b'value')])
                    for hint in ['value','compound']:
                        body=rawdoc([fields({'find':'rows','$db':db,'hint':hint,'projection':{'_id':1},'batchSize':100,'singleBatch':True}),element(3,query,b'filter')])
                        request([name,'index_match',hint],raw_message(body))
                for hint,sort in [('value',{'value':1}),('compound',{'value':-1,'_id':1})]:
                    request(['index_sort',hint],raw_message(BSON.encode({'find':'rows','$db':db,'hint':hint,'projection':{'_id':1},'sort':sort,'batchSize':100,'singleBatch':True})))
                for index,(name,kind,payload) in enumerate(values()):
                    collection='ids'+str(index)
                    document=rawdoc([element(kind,payload,b'_id'),fields({'value':index})])
                    for attempt in range(2):
                        request([name,'id_insert',attempt],raw_message(BSON.encode({'insert':collection,'$db':db}),sequence=(b'documents',[document])))
                    query=rawdoc([element(3,rawdoc([element(kind,payload,b'$eq')]),b'_id')])
                    request([name,'id_find'],raw_message(rawdoc([fields({'find':collection,'$db':db,'batchSize':100,'singleBatch':True}),element(3,query,b'filter')])))
                setup.drop_database(db)
        finally:observe(rows,expected is None)
        compare(actual,expected,[row['case'] for row in rows]);expected=actual
    return 4+len(variants)*2+len(values())*3
