"""Duplicate schema keywords across query, validator and pipeline entry points."""
from itertools import product
from struct import pack
from bson import BSON
from bson.raw_bson import RawBSONDocument
from bulk_write_cases import raw_command
from view_creation_cases import normalized as normalize_replies


def raw_document(pairs):
    body=b''.join(BSON.encode({key:value})[4:-1] for key,value in pairs)
    return RawBSONDocument(pack('<i',len(body)+5)+body+b'\0')


def schemas():
    return [raw_document(pairs) for pairs in [
        [('bsonType','object'),('bsonType','object')],
        [('bsonType','bad'),('bsonType','object')],
        [('unknown',0),('title','x'),('title','y')],
        [('title','x'),('title','y'),('unknown',0)],
        [('description',0),('required',['k']),('required',['k'])],
        [('minimum',0),('minimum',1)]]]


def audit_scenarios():
    kinds=['create_validator','collmod_validator','find','count','distinct',
        'aggregate','facet','lookup','create_view','collmod_view',
        'find_modify','update_query','delete_query','bulk_update','bulk_delete',
        'update_array_filters','find_modify_array_filters','bulk_array_filters',
        'update_pull','find_modify_pull','bulk_pull','partial_index',
        'list_collections','list_databases','explain_find','explain_update','explain_aggregate']
    return product(range(len(schemas())),kinds,['plain','and','nor'],['root','property','allOf'])


def scenarios():
    deferred={'partial_index','explain_update','explain_aggregate'}
    sequence_kinds={'update_query','delete_query','bulk_update','bulk_delete',
        'update_array_filters','bulk_array_filters','update_pull','bulk_pull'}
    for si,kind,logic,nested in audit_scenarios():
        if kind in deferred:continue
        yield si,kind,logic,nested,'inline'
        if kind in sequence_kinds:
            for form in ['body_first','sequence_first']:yield si,kind,logic,nested,form


def sequence_command(address,database,command,form):
    import socket,struct
    field=next(key for key in ['updates','deletes','ops'] if key in command)
    body=b'\0'+BSON.encode({**{k:v for k,v in command.items() if k!=field},'$db':database})
    documents=field.encode()+b'\0'+b''.join(BSON.encode(value) for value in command[field])
    sequence=b'\1'+struct.pack('<i',len(documents)+4)+documents
    payload=b'\0'*4+(body+sequence if form=='body_first' else sequence+body)
    host,port=address.rsplit(':',1)
    with socket.create_connection((host,int(port)),timeout=120) as wire,wire.makefile('rb') as reader:
        wire.sendall(struct.pack('<iiii',len(payload)+16,1,0,2013)+payload)
        header=reader.read(16);assert len(header)==16
        size,_,response_to,opcode=struct.unpack('<iiii',header)
        assert response_to==1 and opcode==2013 and 21<=size<=48_000_000
        response=reader.read(size-16);assert len(response)==size-16 and response[:5]==b'\0'*5
        return RawBSONDocument(response[5:])


def request_for(kind,predicate,db):
    update={'$set':{'matched':True}}
    if kind=='create_validator':return {'create':'validated','validator':predicate}
    if kind=='collmod_validator':return {'collMod':'rows','validator':predicate}
    if kind=='find':return {'find':'rows','filter':predicate}
    if kind=='count':return {'count':'rows','query':predicate}
    if kind=='distinct':return {'distinct':'rows','key':'_id','query':predicate}
    if kind=='aggregate':return {'aggregate':'rows','pipeline':[{'$match':predicate}],'cursor':{}}
    if kind=='facet':return {'aggregate':'rows','pipeline':[{'$facet':{'found':[{'$match':predicate}]}}],'cursor':{}}
    if kind=='lookup':return {'aggregate':'rows','pipeline':[{'$lookup':{'from':'rows','pipeline':[{'$match':predicate}],'as':'found'}}],'cursor':{}}
    if kind=='create_view':return {'create':'filtered','viewOn':'rows','pipeline':[{'$match':predicate}]}
    if kind=='collmod_view':return {'collMod':'filtered','viewOn':'rows','pipeline':[{'$match':predicate}]}
    if kind=='find_modify':return {'findAndModify':'rows','query':predicate,'update':update}
    if kind=='update_query':return {'update':'rows','updates':[{'q':predicate,'u':update,'multi':True}]}
    if kind=='delete_query':return {'delete':'rows','deletes':[{'q':predicate,'limit':0}]}
    if kind=='bulk_update':return {'bulkWrite':1,'ops':[{'update':0,'filter':predicate,'updateMods':update}],'nsInfo':[{'ns':db+'.rows'}]}
    if kind=='bulk_delete':return {'bulkWrite':1,'ops':[{'delete':0,'filter':predicate,'multi':True}],'nsInfo':[{'ns':db+'.rows'}]}
    if kind.endswith('_array_filters'):
        update={'$set':{'a.$[x].matched':True}}
        filters=[{'$and':[{'x':{'$exists':True}},predicate]}]
        if kind=='update_array_filters':return {'update':'rows','updates':[{'q':{},'u':update,'arrayFilters':filters}]}
        if kind=='find_modify_array_filters':return {'findAndModify':'rows','query':{},'update':update,'arrayFilters':filters}
        return {'bulkWrite':1,'ops':[{'update':0,'filter':{},'updateMods':update,'arrayFilters':filters}],'nsInfo':[{'ns':db+'.rows'}]}
    if kind.endswith('_pull'):
        update={'$pull':{'a':predicate}}
        if kind=='update_pull':return {'update':'rows','updates':[{'q':{},'u':update,'multi':True}]}
        if kind=='find_modify_pull':return {'findAndModify':'rows','query':{},'update':update}
        return {'bulkWrite':1,'ops':[{'update':0,'filter':{},'updateMods':update}],'nsInfo':[{'ns':db+'.rows'}]}
    if kind=='partial_index':return {'createIndexes':'rows','indexes':[{'key':{'k':1},'name':'schema_partial','partialFilterExpression':predicate}]}
    if kind=='list_collections':return {'listCollections':1,'filter':predicate,'cursor':{}}
    if kind=='list_databases':return {'listDatabases':1,'filter':predicate}
    if kind.startswith('explain_'):
        inner={'explain_find':'find','explain_update':'update_query','explain_aggregate':'aggregate'}[kind]
        return {'explain':request_for(inner,predicate,db),'verbosity':'queryPlanner'}
    raise AssertionError(kind)


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.schema_duplicate_context_probe
        for si,kind,logic,nested,form in scenarios():
            connection.drop_database(db.name)
            schema=schemas()[si]
            if nested=='property':schema={'properties':{'k':schema}}
            if nested=='allOf':schema={'allOf':[schema]}
            predicate={'$jsonSchema':schema}
            if logic=='and':predicate={'$and':[predicate,{'_id':{'$gte':0}}]}
            if logic=='nor':predicate={'$nor':[predicate]}
            request=request_for(kind,predicate,db.name)
            row={'case':[si,kind,logic,nested,form],'request':BSON.encode(request).hex(),'trace':[]};rows.append(row)
            setup=[{'insert':'rows','documents':[{'_id':0,'k':1,'a':[{'k':1}]},{'_id':1,'k':{'k':1}}]}]
            if kind=='collmod_view':setup.append({'create':'filtered','viewOn':'rows','pipeline':[]})
            commands=[(db.name,c) for c in setup]
            commands.append(('admin' if kind.startswith('bulk_') or kind=='list_databases' else db.name,request))
            if kind in ['create_view','collmod_view']:commands.append((db.name,{'find':'filtered'}))
            commands.extend([(db.name,{'find':'rows','sort':{'_id':1}}),(db.name,{'listCollections':1,'cursor':{}})])
            for database,command in commands:
                try:
                    reply=sequence_command(address,database,command,form) if command is request and form!='inline' else raw_command(address,database,command)
                    row['trace'].append(reply.raw.hex())
                except (AssertionError,OSError) as error:row['trace'].append({'transport_exception':type(error).__name__,'message':str(error)})
        connection.drop_database(db.name)
    return rows


def normalized(rows):
    values=[[normalize_replies([{'trace':[value]}])[0][0] if isinstance(value,str) else value
             for value in row['trace']] for row in rows]
    for value in values:
        # This final command enumerates the complete collection catalog. MongoDB
        # varies its collection order across otherwise identical reference runs.
        # Keep every entry and field; compare this enumeration by unique name.
        if isinstance(value[-1],str):
            catalog=BSON(bytes.fromhex(value[-1])).decode()
            assert catalog['ok']==1 and catalog['cursor']['id']==0
            assert catalog['cursor']['ns'].endswith('.$cmd.listCollections')
            entries=catalog['cursor']['firstBatch']
            assert len({entry['name'] for entry in entries})==len(entries)
            entries.sort(key=lambda entry:entry['name'])
            value[-1]=BSON.encode(catalog).hex()
    return values


def schema_duplicate_contexts(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
