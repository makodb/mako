"""Hashed index construction failures across collection state and index groups."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command

def scenarios():return product(range(3),range(5),range(3),[False,True])

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_hashed_build_phase_probe
        for kind,state,layout,reverse in scenarios():
            connection.drop_database(db.name)
            commands=[]
            if state==1:commands.append({'create':'rows'})
            elif state>=2:
                count=[1,5,20][state-2]
                documents=[{'_id':count-i if reverse else i,'k':i,'other':i,'p':i} for i in range(count)]
                if kind==2:documents[-1]['k']=[99]
                commands.append({'insert':'rows','documents':documents})
            candidate={'key':{'k':'hashed'},'name':'candidate'}
            if kind==0:candidate['unique']=True
            elif kind==1:candidate['key']['other']='hashed'
            ordinary={'key':{'p':1},'name':'ordinary'}
            indexes=[[candidate],[ordinary,candidate],[candidate,ordinary]][layout]
            commands += [{'createIndexes':'rows','indexes':indexes},
                         {'listIndexes':'rows','cursor':{}},
                         {'listCollections':1,'filter':{'name':'rows'},'cursor':{}},
                         {'find':'rows','sort':{'_id':1}}]
            row={'case':[kind,state,layout,reverse],'commands':[BSON.encode(command).hex() for command in commands],'trace':[]}
            rows.append(row)
            for command in commands:row['trace'].append(raw_command(address,db.name,command).raw.hex())
        connection.drop_database(db.name)
    return rows


def index_hashed_build_phase(addresses,client):
    from index_hashed_compare import compare
    return compare(addresses,client,capture,'build-phase')
