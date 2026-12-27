"""View find option validation, API strictness and competing parse errors."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized


def scenarios():
    booleans=['singleBatch','returnKey','showRecordId','noCursorTimeout','allowPartialResults','tailable','awaitData','oplogReplay']
    for field in [*booleans,'min','max']:
        values=[False,True,None,0,1,'x',[],{}] if field in booleans else [None,{}, {'_id':1},[],0,'x']
        for index,strict,phase in product(range(len(values)),[False,True],range(4)):
            command={'find':'v','filter':{},field:values[index]}
            if phase==1:command['filter']={'$unknown':1}
            if phase==2:command['projection']={'key':1,'items':0}
            if phase==3:command['maxTimeMS']='x'
            if strict:command.update(apiVersion='1',apiStrict=True)
            yield ['option',field,index,strict,phase],command
    for limit,batch,natural in product([0,1,2],[0,1,2],[False,True]):
        command={'find':'v','filter':{},'singleBatch':True,'limit':limit,'batchSize':batch}
        if natural:command['sort']={'$natural':1}
        yield ['single_batch',limit,batch,natural],command
    for sort,single,await_ in product([{}, {'$natural':1},{'_id':1}],[False,True],[False,True]):
        yield ['tailable',str(sort),single,await_],{'find':'v','filter':{},'sort':sort,'tailable':True,'awaitData':await_,'singleBatch':single}


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.view_find_options_probe;connection.drop_database(db.name)
        db.base.insert_one({'_id':1,'key':1,'items':[1]})
        setup=raw_command(address,db.name,{'create':'v','viewOn':'base','pipeline':[]}).raw.hex()
        for case,command in scenarios():
            reply=raw_command(address,db.name,command);rows.append({'case':case,'request':BSON.encode(command).hex(),'trace':[setup,reply.raw.hex()]})
            body=BSON(reply.raw).decode();cursor=body.get('cursor',{})
            if cursor.get('id'):db.command({'killCursors':'v','cursors':[cursor['id']]})
        connection.drop_database(db.name)
    return rows


def view_find_options(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
