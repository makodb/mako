"""Visibility changes affect new plans while open cursors retain their index identity."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized


def scenarios():
    for view,kind,multikey,hint,batch,mutation,direction in product([False,True],['find','aggregate'],[False,True],[False,True],[0,1,101],range(4),[1,-1]):
        collection='v' if view else 'rows';query={'key':{'$gte':0}};sort={'key':direction}
        if kind=='find':command={'find':collection,'filter':query,'sort':sort,'batchSize':batch}
        else:command={'aggregate':collection,'pipeline':[{'$match':query},{'$sort':sort}],'cursor':{'batchSize':batch}}
        if hint:command['hint']='candidate'
        yield [view,kind,multikey,hint,batch,mutation,direction],command


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_modify_cursor_probe
        for case,command in scenarios():
            view,kind,multikey,hint,batch,mutation,direction=case
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id':i,'key':[i,i+10] if multikey else i,'aux':0} for i in range(4)])
            db.rows.create_index('key',name='candidate');db.rows.create_index('aux',name='other')
            setup=[]
            if view:setup=[raw_command(address,db.name,{'create':'v','viewOn':'rows','pipeline':[]}).raw.hex()]
            opened=raw_command(address,db.name,command);trace=[*setup,opened.raw.hex()]
            cursor=BSON(opened.raw).decode().get('cursor',{});collection='v' if view else 'rows'
            options=[{'name':'candidate','hidden':True},{'name':'candidate','hidden':False},{'name':'candidate','hidden':True},{'name':'other','hidden':True}]
            changes=[options[mutation]]
            if mutation==2:changes.append({'name':'candidate','hidden':False})
            for index in changes:trace.append(raw_command(address,db.name,{'collMod':'rows','index':index}).raw.hex())
            for _ in range(10):
                if not cursor.get('id'):break
                reply=raw_command(address,db.name,{'getMore':cursor['id'],'collection':collection,'batchSize':1});trace.append(reply.raw.hex());cursor=BSON(reply.raw).decode().get('cursor',{})
            else:raise AssertionError(case)
            new={'find':collection,'filter':{'key':{'$gte':0}},'sort':{'key':direction},'hint':'candidate'}
            trace.append(raw_command(address,db.name,new).raw.hex())
            rows.append({'case':case,'request':BSON.encode(command).hex(),'trace':trace})
        connection.drop_database(db.name)
    return rows


def index_modify_cursors(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
