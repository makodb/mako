"""Reference audit of hashed key creation, arrays, membership and build cleanup."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command

def patterns():
    return [{'k':'hashed'}, {'prefix':1,'k':'hashed'},
            {'k':'hashed','suffix':-1}, {'k.x':'hashed'},
            {'prefix.x':1,'k':'hashed'}]

def documents():
    values=[{}, {'k':None}, {'k':12.9}, {'k':{'x':7}},
            {'k':{'x':[7,8]}}, {'k':[]}, {'k':[7]}, {'k':[{'x':7}]},
            {'k':{'x':[]}}, {'prefix':[],'k':7}, {'prefix':[1],'k':7},
            {'suffix':[2],'k':7}, {'prefix':{'x':[3]},'k':7},
            {'k':{'nested':[1,2]}}, {'k':[7],'m':0},
            {'prefix':[1],'k':7,'m':0}]
    return [{'_id':1,'m':1,'prefix':1,'suffix':2,**value} for value in values]

def scenarios():
    return product(range(len(patterns())),range(3),range(len(documents())),[False,True])

def capture(address,client,rows=None):
    if rows is None:rows=[]
    options=[{}, {'sparse':True}, {'partialFilterExpression':{'m':1}}]
    with client(address) as connection:
        db=connection.index_hashed_key_probe
        for ki,oi,di,present in scenarios():
            connection.drop_database(db.name)
            spec={'key':patterns()[ki],'name':'candidate',**options[oi]}
            document=documents()[di]
            create={'createIndexes':'rows','indexes':[spec]}
            insert={'insert':'rows','documents':[document]}
            commands=[insert,create] if present else [create,insert]
            commands += [{'listIndexes':'rows','cursor':{}},
                         {'find':'rows','sort':{'_id':1}},
                         {'find':'rows','hint':'candidate'},
                         {'count':'rows','hint':'candidate'},
                         {'aggregate':'rows','pipeline':[{'$project':{'hash':{'$toHashedIndexKey':'$k'}}}],'cursor':{}}]
            row={'case':[ki,oi,di,present],'index':BSON.encode(spec).hex(),
                 'document':BSON.encode(document).hex(),
                 'commands':[BSON.encode(command).hex() for command in commands],'trace':[]}
            rows.append(row)
            for command in commands:
                row['trace'].append(raw_command(address,db.name,command).raw.hex())
        connection.drop_database(db.name)
    return rows


def index_hashed_key(addresses,client):
    from index_hashed_compare import compare
    return compare(addresses,client,capture,'key')
