"""Identifier scan explanations for bounds, hints, ordering and residual filters."""
from itertools import product
from explain_point_cases import setup


def point_requests():
    predicates=[{'_id':3},{'_id':{'$eq':3}},{'$and':[{'_id':3}]},
                {'$or':[{'_id':3}]},{'_id':{'$in':[3]}},{'_id':{'$gte':3,'$lte':3}}]
    for collection,level,(index,predicate),sort,skip,projection in product(
            ['missing','empty','rows'],['queryPlanner','executionStats','allPlansExecution'],
            enumerate(predicates),[{}, {'sort':{'_id':1}}, {'sort':{'_id':-1}}, {'sort':{'a':1}}],
            [{},{'skip':1}],[{}, {'projection':{'_id':0,'a':1}}]):
        # The earlier point group covers these 144 direct-lookup cases.
        if not skip and (index==0 or index<5 and not sort):continue
        yield [collection,level,index,repr(sort),repr(skip),repr(projection)],{
            'explain':{'find':collection,'filter':predicate,**sort,**skip,**projection},'verbosity':level}


def range_requests():
    predicates=[{}, {'_id':3},{'_id':{'$eq':3}},{'$and':[{'_id':3}]},
        {'$or':[{'_id':3}]},{'_id':{'$in':[3]}},{'_id':{'$gte':3,'$lte':3}},
        {'_id':{'$gt':3,'$lt':10}},{'_id':{'$gte':3,'$lte':10}},
        {'_id':{'$lt':3}},{'_id':{'$gte':3}},{'_id':{'$gt':500}},
        {'_id':{'$lte':-1}},{'_id':{'$gt':10,'$lt':3}},
        {'_id':{'$gte':3},'a':2},{'a':1},{'a':{'$gte':1,'$lt':3}}]
    options=[{'hint':'_id_'},{'hint':{'_id':1}}, {'hint':'_id_','sort':{'_id':1}},
        {'hint':'_id_','sort':{'_id':-1}},{'hint':'_id_','skip':2,'limit':3},
        {'hint':'_id_','projection':{'_id':0,'a':1}},
        {'hint':'_id_','sort':{'a':1,'_id':1}},
        {'hint':'_id_','sort':{'a':1,'_id':1},'skip':2,'limit':3,'projection':{'_id':0,'a':1}}]
    for collection,level,(index,predicate),option in product(
            ['missing','empty','rows'],['queryPlanner','executionStats','allPlansExecution'],
            enumerate(predicates),options):
        yield [collection,level,index,repr(option)],{
            'explain':{'find':collection,'filter':predicate,**option},'verbosity':level}


def observe(rows, reference):pass


def value_requests():
    from explain_point_values_cases import requests
    for case,command in requests():
        for option in [{'hint':'_id_'},{'hint':'_id_','sort':{'_id':-1}},
                       {'hint':'_id_','skip':1}]:
            yield [*case,repr(option)],{**command,'explain':{**command['explain'],**option}}


def explain_index_points(addresses,client):
    from explain_sort_cases import check
    return check(addresses,client,list(point_requests()),observe,setup)


def explain_identifier_ranges(addresses,client):
    from explain_sort_cases import check
    return check(addresses,client,list(range_requests()),observe,setup)


def explain_identifier_values(addresses,client):
    from explain_sort_cases import check
    return check(addresses,client,list(value_requests()),observe,setup)
