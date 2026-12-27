"""Exact bulk-result batch boundaries and cursors independent of collections."""
from itertools import product
import hashlib,socket,struct
from bson import BSON,Int64
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command

def sequence_command(address,command,sequences):
    host,port=address.rsplit(':',1)
    body=b'\0'*5+BSON.encode({**command,'$db':'admin'})
    for name,rows in sequences:
        payload=name.encode()+b'\0'+b''.join(BSON.encode(row) for row in rows)
        body+=b'\1'+struct.pack('<i',len(payload)+4)+payload
    with socket.create_connection((host,int(port)),timeout=120) as wire,wire.makefile('rb') as reader:
        wire.sendall(struct.pack('<iiii',len(body)+16,1,0,2013)+body)
        header=reader.read(16);assert len(header)==16
        size,_,response,opcode=struct.unpack('<iiii',header)
        assert response==1 and opcode==2013 and 21<=size<=48_000_000
        body=reader.read(size-16);assert len(body)==size-16 and body[:5]==b'\0'*5
        return RawBSONDocument(body[5:])

def fingerprint(reply):
    fields={key:reply[key] for key in reply}
    if 'cursor' in fields:
        cursor={key:fields['cursor'][key] for key in fields['cursor']}
        assert isinstance(cursor['id'],Int64)
        cursor['id']=Int64(bool(cursor['id']))
        fields['cursor']={key:cursor[key] for key in sorted(cursor)}
    return hashlib.sha256(BSON.encode({key:fields[key] for key in sorted(fields)})).hexdigest()

def observe(label,replies,reference):
    """Artifact runners retain compressed raw BSON replies and original cursor ids."""

def bulk_write_cursor_boundaries(addresses,client):
    expected=None
    first_length=8*1024*1024
    overhead=len(BSON.encode({'ok':1.0,'idx':0,'n':1,'nModified':0,'upserted':{'_id':''}}))
    second_length=16*1024*1024-9-first_length-2*overhead
    for address in reversed(addresses):
        actual=[];labels=[]
        with client(address) as connection:
            for offset,batch_size,drop in product([-1,0,1],[None,0,1],[False,True]):
                label=[offset,batch_size,drop];labels.append(label)
                connection.drop_database('bulk_cursor')
                identifiers=['a'*first_length,'b'*(second_length+offset)]
                operations=[{'update':0,'filter':{'_id':identifier},'updateMods':{'$set':{'n':number}},'upsert':True} for number,identifier in enumerate(identifiers)]
                operations.append({'insert':0,'document':{'_id':3,'n':2}})
                command={'bulkWrite':1}
                if batch_size is not None:command['cursor']={'batchSize':batch_size}
                reply=sequence_command(address,command,[('ops',operations),('nsInfo',[{'ns':'bulk_cursor.rows'}])])
                stored=list(connection.bulk_cursor.rows.find({}, {'_id':0,'n':1}).sort('n',1))
                assert stored==[{'n':0},{'n':1},{'n':2}],(label,'writes before getMore',stored)
                if drop:connection.drop_database('bulk_cursor')
                replies=[reply];cursor=reply.get('cursor',{});opening=cursor.get('id',0)
                while cursor.get('id'):
                    reply=raw_command(address,'admin',{'getMore':cursor['id'],'collection':'$cmd.bulkWrite','batchSize':2})
                    replies.append(reply)
                    if not reply.get('ok'):break
                    cursor=reply['cursor'];assert cursor['id'] in (0,opening)
                observe(label,replies,expected is None)
                actual.append([fingerprint(reply) for reply in replies])
                connection.drop_database('bulk_cursor')
            compare(actual,expected,labels);expected=actual
    return len(actual)

def bulk_write_result_limits(addresses,client):
    expected=None
    first_length=15*1024*1024
    overhead=len(BSON.encode({'ok':1.0,'idx':0,'n':1,'nModified':0,'upserted':{'_id':''}}))
    second_length=30*1024*1024-first_length-2*overhead
    for address in reversed(addresses):
        actual=[];labels=[]
        with client(address) as connection:
            configurations=[(offset,errors,w,False,'insert') for offset,errors,w in product([-1,0,1],[False,True],[0,1])]
            configurations += [(0,False,1,ordered,kind) for ordered,kind in product([False,True],['update','delete'])]
            for offset,errors,w,ordered,kind in configurations:
                label=['limit',offset,errors,w,ordered,kind];labels.append(label)
                connection.drop_database('bulk_cursor')
                identifiers=['a'*first_length,'b'*(second_length+offset)]
                operations=[{'update':0,'filter':{'_id':identifier},'updateMods':{'$set':{'n':number}},'upsert':True} for number,identifier in enumerate(identifiers)]
                operation={'insert':0,'document':{'_id':3,'n':2}}
                if kind=='update':operation={'update':0,'filter':{'n':0},'updateMods':{'$set':{'out':1}}}
                if kind=='delete':operation={'delete':0,'filter':{'n':0}}
                operations += [operation,{'insert':0,'document':{'_id':4,'n':3}}]
                command={'bulkWrite':1,'errorsOnly':errors,'ordered':ordered,'writeConcern':{'w':w}}
                reply=sequence_command(address,command,[('ops',operations),('nsInfo',[{'ns':'bulk_cursor.rows'}])])
                stored=list(connection.bulk_cursor.rows.find({}, {'_id':0,'n':1,'out':1}).sort('n',1))
                replies=[reply];cursor=reply.get('cursor',{});opening=cursor.get('id',0)
                while cursor.get('id'):
                    reply=raw_command(address,'admin',{'getMore':cursor['id'],'collection':'$cmd.bulkWrite','batchSize':2})
                    replies.append(reply)
                    if not reply.get('ok'):break
                    cursor=reply['cursor'];assert cursor['id'] in (0,opening)
                observe(label,replies,expected is None)
                actual.append([[fingerprint(reply) for reply in replies],BSON.encode({'rows':stored}).hex()])
                connection.drop_database('bulk_cursor')
            compare(actual,expected,labels);expected=actual
    return len(actual)

def bulk_write_reply_sizes(addresses,client):
    expected=None
    large='x'*(8*1024*1024+8192+100)
    for address in reversed(addresses):
        actual=[];labels=[]
        with client(address) as connection:
            for kind,w in product(['insert_same','insert_different','insert_then_update','update'],[0,1]):
                label=['oversized',kind,w];labels.append(label)
                connection.drop_database('bulk_cursor')
                if kind=='update':
                    connection.bulk_cursor.rows.insert_many([{'_id':1,'n':large},{'_id':2,'n':0}])
                    connection.bulk_cursor.rows.create_index('n',name='unique_n',unique=True)
                    first={'update':0,'filter':{'_id':2},'updateMods':{'$set':{'n':large}}}
                else:
                    connection.bulk_cursor.rows.insert_one({'_id':large,'n':0})
                    first={'insert':0,'document':{'_id':large,'n':1}}
                second={'insert':1 if kind=='insert_different' else 0,'document':{'_id':3,'n':2}}
                if kind=='insert_then_update':second={'update':0,'filter':{'n':0},'updateMods':{'$set':{'out':1}}}
                command={'bulkWrite':1,'ordered':False,'writeConcern':{'w':w}}
                reply=sequence_command(address,command,[('ops',[first,second]),('nsInfo',[{'ns':'bulk_cursor.rows'},{'ns':'bulk_cursor.other'}])])
                stored=[list(connection.bulk_cursor[name].find({}, {'_id':0,'n':0}).sort('_id',1)) for name in ['rows','other']]
                # Preserve write effects without repeating the large indexed value.
                counts=[connection.bulk_cursor[name].count_documents({}) for name in ['rows','other']]
                observe(label,[reply],expected is None)
                actual.append([fingerprint(reply),BSON.encode({'rows':stored}).hex(),counts])
                connection.drop_database('bulk_cursor')
            compare(actual,expected,labels);expected=actual
    return len(actual)

def bulk_write_oversized_results(addresses,client):
    expected=None
    field='x'*(8*1024*1024+8192+100)
    for address in reversed(addresses):
        actual=[];labels=[]
        with client(address) as connection:
            for kind,w in product(['insert_same','insert_different','insert_then_update','update'],[0,1]):
                label=['oversized_field',kind,w];labels.append(label)
                connection.drop_database('bulk_cursor')
                if kind=='update':
                    connection.bulk_cursor.rows.insert_many([{'_id':1,'n':{field:1}},{'_id':2,'n':0}])
                    connection.bulk_cursor.rows.create_index('n',name='u',unique=True)
                    first={'update':0,'filter':{'_id':2},'updateMods':{'$set':{'n':{field:1}}}}
                else:
                    connection.bulk_cursor.rows.insert_one({'_id':{field:1},'n':0})
                    first={'insert':0,'document':{'_id':{field:1},'n':1}}
                second={'insert':1 if kind=='insert_different' else 0,'document':{'_id':4,'n':2}}
                if kind=='insert_then_update':second={'update':0,'filter':{'n':0},'updateMods':{'$set':{'out':1}}}
                command={'bulkWrite':1,'ordered':False,'writeConcern':{'w':w}}
                reply=sequence_command(address,command,[('ops',[first,second]),('nsInfo',[{'ns':'bulk_cursor.rows'},{'ns':'bulk_cursor.other'}])])
                stored=[list(connection.bulk_cursor[name].find({}, {'_id':0,'n':0}).sort('_id',1)) for name in ['rows','other']]
                observe(label,[reply],expected is None)
                actual.append([fingerprint(reply),BSON.encode({'rows':stored}).hex()])
                connection.drop_database('bulk_cursor')
            compare(actual,expected,labels);expected=actual
    return len(actual)
