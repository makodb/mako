"""Reference audit of hashed-index uniqueness preparation and conversion."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command

def scenarios():
    return product(range(3),range(4),[False,True],['none','prepare','dry-run','convert'])

def capture(address,client,rows=None):
    if rows is None:rows=[]
    patterns=[{'k':'hashed'},{'m':1,'k':'hashed'},{'_id':'hashed'}]
    with client(address) as connection:
        db=connection.index_hashed_unique_probe
        for ki,data,prepared,action in scenarios():
            connection.drop_database(db.name)
            docs=[] if data==0 else [{'_id':2.1,'k':2.1,'m':1},
                {'_id':2.9 if data in [1,2] else 3.1,'k':2.1 if data==1 else 2.9 if data==2 else 3.1,'m':1}]
            spec={'key':patterns[ki],'name':'candidate',**({'prepareUnique':True} if prepared else {})}
            commands=[]
            if docs:commands.append({'insert':'rows','documents':docs})
            commands.append({'createIndexes':'rows','indexes':[spec]})
            if action=='prepare':commands.append({'collMod':'rows','index':{'name':'candidate','prepareUnique':True}})
            elif action in ['dry-run','convert']:
                commands.append({'collMod':'rows','index':{'name':'candidate','unique':True},**({'dryRun':True} if action=='dry-run' else {})})
            commands += [
                {'insert':'rows','documents':[{'_id':4.1,'k':2.2,'m':1}]},
                {'insert':'rows','documents':[{'_id':4.2,'k':8,'m':1}]},
                {'update':'rows','updates':[{'q':{'_id':2.1},'u':{'$set':{'k':8}}}]},
                {'delete':'rows','deletes':[{'q':{'_id':4.1},'limit':1}]},
                {'insert':'rows','documents':[{'_id':4.3,'k':2.2,'m':1}]},
                {'listIndexes':'rows','cursor':{}}, {'find':'rows','sort':{'_id':1}}]
            row={'case':[ki,data,prepared,action],'index':BSON.encode(spec).hex(),
                 'commands':[BSON.encode(command).hex() for command in commands],'trace':[]}
            rows.append(row)
            for command in commands:
                row['trace'].append(raw_command(address,db.name,command).raw.hex())
        connection.drop_database(db.name)
    return rows


def index_hashed_unique(addresses,client):
    from index_hashed_compare import compare
    return compare(addresses,client,capture,'unique')
