"""Index selection handles duplicate patterns, hidden variants and catalog namespaces."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized


def scenarios():
    patterns=[{'key':1},{'key':1.0},{'key':-1},{'key':1,'other':-1},{'other':-1,'key':1},{}, {'key':True}]
    selections=[{'name':'one'},{'name':'two'},*[{'keyPattern':p} for p in patterns]]
    for state,selection,value in product(range(5),range(len(selections)),[False,True]):
        yield [state,selection,value],{'collMod':'rows','index':{**selections[selection],'hidden':value}}


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_modify_selection_probe
        for case,command in scenarios():
            connection.drop_database(db.name)
            indexes=[{'key':{'key':1},'name':'one'}]
            if case[0]==1:indexes.append({'key':{'key':1},'name':'two','sparse':True})
            if case[0]==2:indexes.append({'key':{'key':1},'name':'two','unique':True})
            if case[0]==3:indexes.append({'key':{'key':1},'name':'two','sparse':True,'hidden':True})
            if case[0]==4:indexes=[{'key':{'key':1,'other':-1},'name':'one'},{'key':{'other':-1,'key':1},'name':'two'}]
            setup=[{'insert':'rows','documents':[{'_id':0,'key':0,'other':0},{'_id':1,'key':1,'other':1}]},{'createIndexes':'rows','indexes':indexes}]
            trace=[raw_command(address,db.name,request).raw.hex() for request in setup]
            trace.extend(raw_command(address,db.name,request).raw.hex() for request in [command,{'listIndexes':'rows','cursor':{}}])
            rows.append({'case':case,'request':BSON.encode(command).hex(),'trace':trace})
        connection.drop_database(db.name)
    return rows


def index_modify_selections(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
