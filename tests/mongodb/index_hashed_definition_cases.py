"""Reference audit of hashed-index key patterns and option precedence."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command

def patterns():
    return [{'k':'hashed'}, {'prefix':1,'k':'hashed'},
            {'k':'hashed','suffix':-1}, {'k.x':'hashed'},
            {'k':'hashed','other':'hashed'}, {'_id':'hashed'},
            {'$**':'hashed'}, {'k':'hashed','a':'text'},
            {'a':'text','k':'hashed'}, {'k':'hashed','a':'2dsphere'},
            {'k':'hashed','a':0}, {'k':'hashed','a':[]}]

def options():
    return [{}, {'unique':True}, {'unique':False},
            {'prepareUnique':True}, {'prepareUnique':False}, {'sparse':True},
            {'partialFilterExpression':{'m':1}}, {'expireAfterSeconds':1},
            {'hidden':True}, {'hashVersion':0}, {'hashVersion':1},
            {'hashVersion':-1}, {'seed':1}, {'seed':'1'}, {'v':1}, {'v':2},
            {'collation':{'locale':'simple'}}, {'collation':{'locale':'en'}}]

def scenarios():
    return product(range(len(patterns())),range(len(options())-1),range(4))

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_hashed_definition_probe
        for ki,oi,state in scenarios():
            connection.drop_database(db.name)
            spec={'key':patterns()[ki],'name':'candidate',**options()[oi]}
            commands=[]
            if state==1:commands.append({'create':'rows'})
            elif state in [2,3]:
                commands.append({'insert':'rows','documents':[{'_id':1,'k':7 if state==2 else [7],
                    'm':1,'prefix':1,'suffix':2,'other':3,'a':0}]})
            commands += [{'createIndexes':'rows','indexes':[spec]},
                         {'listIndexes':'rows','cursor':{}},
                         {'find':'rows','sort':{'_id':1}},
                         {'listCollections':1,'filter':{'name':'rows'},'cursor':{}}]
            row={'case':[ki,oi,state],'index':BSON.encode(spec).hex(),
                 'commands':[BSON.encode(command).hex() for command in commands],'trace':[]}
            rows.append(row)
            for command in commands:
                row['trace'].append(raw_command(address,db.name,command).raw.hex())
        connection.drop_database(db.name)
    return rows


def index_hashed_definition(addresses,client):
    from index_hashed_compare import compare
    return compare(addresses,client,capture,'definition')
