"""Parallel-array field names follow the current array expansion level."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from view_creation_cases import normalized

def patterns():
    return [{'a':1,'b':1},{'a.x':1,'b.y':1},{'a.x':1,'a.y':1},
        {'a.b.x':1,'a.b.y':1},{'a':1,'b':1,'c':1}]

def documents():
    return [{'a':[1,2],'b':[3,4],'c':[5,6]},
        {'a':{'x':[1,2]},'b':{'y':[3,4]}},
        {'a':[{'x':[1,2],'y':[3,4]}]},
        {'a':{'x':[1,2],'y':[3,4]}},
        {'a':{'b':{'x':[1,2],'y':[3,4]}}},
        {'a':[{'b':{'x':[1,2],'y':[3,4]}}]},
        {'a':[],'b':[]}, {'a':[{'x':1,'y':2},{'x':3,'y':4}]}]

def scenarios():
    return product(range(5),range(8),[False,True])

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_parallel_array_probe
        for pi,di,partial in scenarios():
            connection.drop_database(db.name)
            spec={'key':patterns()[pi],'name':'candidate'}
            if partial:spec['partialFilterExpression']={'enabled':True}
            row={'case':[pi,di,partial],'requests':[],'trace':[]};rows.append(row)
            for command in [{'createIndexes':'rows','indexes':[spec]},
                {'insert':'rows','documents':[{'_id':0,'enabled':True,**documents()[di]}]},
                {'find':'rows','sort':{'_id':1}},{'listIndexes':'rows','cursor':{}}]:
                row['requests'].append(BSON.encode(command).hex())
                row['trace'].append(raw_command(address,db.name,command).raw.hex())
        connection.drop_database(db.name)
    return rows

def index_parallel_arrays(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
