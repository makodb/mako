"""Long and deep index keys use raw BSON sizes; unbounded scans use local order."""
from bson import BSON, Decimal128, Int64, Binary, MinKey, MaxKey
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command
from data_size_cases import summary
import hashlib

def observe(rows,reference):pass
def nested(depth):
    value=1
    for _ in range(depth):value={'x':value}
    return value

def data_size_records(addresses,client):
    expected=None
    for address in reversed(addresses):
        actual,labels,captures=[],[],[]
        with client(address) as connection:
            db=connection.data_size_records;connection.drop_database(db.name)
            scenarios=[
                ('long_identifier','_id',[{'_id':'q'*(1024*1024+20)+str(i),'v':i} for i in range(3)]),
                ('long_secondary','n',[{'_id':i,'n':'λ'*20000+str(i),'v':Binary(b'\x00\xff'*(i+1))} for i in range(3)]),
                ('deep_identifier','_id',[{'_id':nested(128),'v':1},{'_id':nested(178),'v':2}]),
                ('deep_secondary','n',[{'_id':1,'n':nested(128)},{'_id':2,'n':nested(178)}]),
                ('mixed_scalars','n',[{'_id':i,'n':value,'p':'λ'*(i+1)} for i,value in enumerate([None,-1,0,1.5,Decimal128('2.25'),'a',{'x':1},Binary(b'x'),False,True])]),
            ]
            codec=CodecOptions(document_class=RawBSONDocument)
            for name,key,documents in scenarios:
                db[name].insert_many(documents)
                if key!='_id':db[name].create_index(key,name='candidate')
                stored=list(db[name].with_options(codec_options=codec).find().hint([('$natural',1)]))
                lengths=[len(row.raw) for row in stored];state=[(len(row.raw),hashlib.sha256(row.raw).hexdigest()) for row in stored]
                for estimate in [False,True]:
                    for limit in [{},{'maxObjects':1},{'maxSize':1}]:
                        command={'dataSize':db.name+'.'+name,'min':{key:MinKey()},'max':{key:MaxKey()},'estimate':estimate,**limit}
                        reply=raw_command(address,db.name,command);value=summary(reply)
                        if not limit:
                            assert reply['numObjects']==len(stored)
                            assert reply['size']==(sum(lengths)//len(lengths)*len(lengths) if estimate else sum(lengths))
                        label=[name,estimate,limit]
                        captures.append({'case':label,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'summary':value,'stored':state})
                        actual.append(value);labels.append(label)
            # Limits on an unbounded scan depend on the storage engine's natural
            # order. Use an independently fetched raw $natural sequence as oracle.
            db.natural.insert_many([{'_id':value,'payload':'λ'*(i*13+1)} for i,value in enumerate([9,-2,'a',Int64(2**60),3,None])])
            rows=list(db.natural.with_options(codec_options=codec).find().hint([('$natural',1)]))
            lengths=[len(row.raw) for row in rows];state=[(len(row.raw),hashlib.sha256(row.raw).hexdigest()) for row in rows]
            for estimate in [False,True]:
                for max_size,max_objects in [(0,0),(1,0),(100,0),(0,-1),(0,1),(0,len(rows)-1),(0,len(rows)),(100,2)]:
                    size=count=0;reached=False
                    for length in lengths:
                        size+=length;count+=1
                        if not estimate and ((max_size!=0 and size>max_size) or (max_objects!=0 and count>max_objects)):
                            reached=True;break
                    command={'dataSize':db.name+'.natural','maxSize':max_size,'maxObjects':max_objects,'estimate':estimate}
                    reply=raw_command(address,db.name,command);value=summary(reply)
                    assert reply['size']==size and reply['numObjects']==count and reply.get('maxReached',False)==reached,(dict(reply),size,count,reached,state)
                    label=['natural',estimate,max_size,max_objects]
                    captures.append({'case':label,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'summary':value,'natural_order':state,'independent_expected':{'size':size,'numObjects':count,'maxReached':reached}})
                    actual.append(['matches independent natural-order oracle',estimate,max_size,max_objects]);labels.append(label)
            connection.drop_database(db.name)
        observe(captures,expected is None);compare(actual,expected,labels);expected=actual
    return len(actual)
