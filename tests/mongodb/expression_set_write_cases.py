"""Set-expression query semantics and complete write error replies."""
from itertools import product

def requests():
    expressions=[{'$setIsSubset':['$missing',[1]]},{'$setIsSubset':['$a',[1]]},
                 {'$setEquals':['$v',{'$divide':['$a',0]},[9]]}]
    selectors=[{}, {'_id':0}, {'_id':{'$gte':0}}, {'a':2}, {'$or':[{'_id':0},{'_id':1}]}]
    for collection,(index,expression),selector,hint,operation in product(['missing','empty','rows'],
            enumerate(expressions),selectors,[{}, {'hint':{'$natural':1}}, {'hint':'_id_'}, {'hint':'a_1'}],
            ['delete_one','delete_many','update_one','update_many','find_remove','find_update']):
        query={**selector,'$expr':expression}
        if operation.startswith('delete'):
            command={'delete':collection,'deletes':[{'q':query,'limit':int(operation=='delete_one'),**hint}]}
        elif operation.startswith('update'):
            command={'update':collection,'updates':[{'q':query,'u':{'$set':{'x':1}},'multi':operation=='update_many',**hint}]}
        else:
            command={'findAndModify':collection,'query':query,**hint,
                     **({'remove':True} if operation=='find_remove' else {'update':{'$set':{'x':1}}})}
        yield [collection,index,repr(selector),repr(hint),operation],command

def setup(db):
    db.create_collection('empty')
    db.rows.insert_one({'_id':0,'v':[1,2],'a':2})
    db.rows.create_index('a',name='a_1');db.empty.create_index('a',name='a_1')


def observe(rows,reference):pass


def expression_set_write_plans(addresses,client):
    from bson import BSON
    from bulk_write_cases import raw_command
    cases=list(requests());expected=None
    for address in reversed(addresses):
        rows=[]
        with client(address) as connection:
            connection.drop_database('set_write_checks');db=connection.set_write_checks;setup(db)
            before=[BSON.encode(row).hex() for row in db.rows.find().sort('_id')]
            try:
                for case,command in cases:
                    row={'case':case,'command':BSON.encode(command).hex()};rows.append(row)
                    reply=raw_command(address,db.name,command)
                    row['reply']=reply.raw.hex();row['normalized']=BSON(reply.raw).decode()
            finally:observe(rows,expected is None)
            actual=[row['normalized'] for row in rows]
            after=[BSON.encode(row).hex() for row in db.rows.find().sort('_id')]
            assert before==after and sorted(db.list_collection_names())==['empty','rows']
            if expected is not None:
                differences=[(cases[index][0],left,right) for index,(left,right) in enumerate(zip(actual,expected,strict=True)) if left!=right]
                assert not differences,(len(differences),differences[:12])
            expected=actual
            connection.drop_database(db.name)
    return len(cases)
