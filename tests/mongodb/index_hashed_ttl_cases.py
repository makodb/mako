"""Hashed TTL metadata does not expire data over two observed TTL cycles."""
from datetime import datetime, timezone
import time
from bson import BSON
from bulk_write_cases import canonical, raw_command


def observe(rows, reference):
    """Focused runners retain commands and surviving documents."""


def index_hashed_ttl(addresses, client):
    definitions=[('ascending',1,{}),('descending',-1,{}),('hashed','hashed',{}),
                 ('hashed_hidden','hashed',{'hidden':True}),('hashed_sparse','hashed',{'sparse':True}),
                 ('hashed_partial','hashed',{'partialFilterExpression':{'m':1}})]
    old=datetime(1999,1,1,tzinfo=timezone.utc)
    documents=[{'_id':0,'k':old,'m':1},{'_id':1,'k':datetime(2099,1,1,tzinfo=timezone.utc),'m':1},
               {'_id':2,'k':'old','m':1},{'_id':3,'k':None,'m':1},{'_id':4,'m':1},{'_id':5,'k':old,'m':0}]
    connections=[client(address) for address in addresses];captures=[[] for _ in addresses];traces=[[] for _ in addresses]
    try:
        for engine,(address,connection) in enumerate(zip(addresses,connections)):
            db=connection.index_hashed_ttl_probe;connection.drop_database(db.name)
            for name,direction,options in definitions:
                commands=[{'insert':name,'documents':documents},
                          {'createIndexes':name,'indexes':[{'key':{'k':direction},'name':'ttl','expireAfterSeconds':1,**options}]},
                          {'listIndexes':name,'cursor':{}}]
                replies=[raw_command(address,db.name,command) for command in commands]
                assert all(reply['ok']==1 for reply in replies)
                captures[engine].append({'case':['setup',name],'commands':[BSON.encode(c).hex() for c in commands],
                                         'trace':[r.raw.hex() for r in replies]})
                traces[engine].append([canonical(reply) for reply in replies])
        for phase in range(2):
            for connection in connections:
                for name in ['ascending','descending']:
                    connection.index_hashed_ttl_probe[name].insert_one({'_id':100+phase,'k':old,'m':1})
            pending={(engine,name) for engine in range(len(connections)) for name in ['ascending','descending']}
            deadline=time.monotonic()+130
            while pending and time.monotonic()<deadline:
                for engine,name in list(pending):
                    ids=sorted(row['_id'] for row in connections[engine].index_hashed_ttl_probe[name].find({}, {'_id':1}))
                    if ids==[1,2,3,4]:pending.remove((engine,name))
                if pending:time.sleep(.25)
            assert not pending,('TTL control did not expire',phase,pending)
            for engine,address in enumerate(addresses):
                for name,direction,_ in definitions:
                    command={'find':name,'sort':{'_id':1}}
                    reply=raw_command(address,'index_hashed_ttl_probe',command)
                    ids=[row['_id'] for row in reply['cursor']['firstBatch']]
                    assert ids==([0,1,2,3,4,5] if direction=='hashed' else [1,2,3,4]),(phase,name,ids)
                    captures[engine].append({'case':[phase,name],'commands':[BSON.encode(command).hex()],'trace':[reply.raw.hex()]})
                    traces[engine].append(canonical(reply))
        assert traces[0]==traces[1]
        return 12
    finally:
        for engine,connection in enumerate(connections):
            observe(captures[engine],engine==1)
            connection.drop_database('index_hashed_ttl_probe');connection.close()
