"""Equivalent single-equality forms that select explain's direct lookup."""
from itertools import product


def requests():
    predicates=[{'_id':3},{'_id':{'$eq':3}},{'$and':[{'_id':3}]},
                {'$or':[{'_id':3}]},{'_id':{'$in':[3]}}]
    for collection,level,(index,predicate),projection in product(
            ['missing','empty','rows'],['queryPlanner','executionStats','allPlansExecution'],
            enumerate(predicates),[{}, {'projection':{'_id':0,'a':1}}]):
        sorts=[{}, {'sort':{'_id':1}}, {'sort':{'_id':-1}}, {'sort':{'a':1}}] if index==0 else [{}]
        for sort in sorts:
            yield [collection,level,index,repr(sort),repr(projection)],{
                'explain':{'find':collection,'filter':predicate,**sort,**projection},'verbosity':level}


def setup(db):
    db.create_collection('empty')
    db.rows.insert_many([{'_id':i,'a':i%4} for i in range(11)])


def observe(rows,reference):pass


def explain_point_forms(addresses,client):
    from explain_sort_cases import check
    return check(addresses,client,list(requests()),observe,setup)
