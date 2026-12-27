"""Raw BSON, missing slots, and nested sets in array sorting."""
from itertools import product
from bson import BSON
from bson.raw_bson import RawBSONDocument
from expression_let_raw_cases import legacy
from expression_iteration_cases import observe
from expression_sequence_cases import MODES
from aggregate_cases import compare

def cases():
    cases=[]
    ROW={'_id':0,'v':[3,1,2],'w':[2,4]}
    def add(kind,row,expr,modes=MODES[:7]):
     for mode in modes:cases.append((kind,row,expr,mode))
    def sort(expr,spec):return {'$sortArray':{'input':expr,'sortBy':spec}}
    for kind,position,spec in product(['undefined','symbol'],['input','member','field','direction','field_direction'],[1,-1,{'a':1}]):
     scalar=None if kind=='undefined' else 'x';row=ROW;operand='$v'
     if position=='input':operand=legacy({'$literal':scalar},'$literal',kind)
     elif position=='member':row=legacy(ROW|{'v':[scalar,0,None,'x']},'0',kind)
     elif position=='field':row=legacy(ROW|{'v':[{'a':scalar},{'a':0},{'a':None},{}]},'a',kind)
     args={'input':operand,'sortBy':spec}
     if position=='direction':args=legacy({'input':operand,'sortBy':scalar},'sortBy',kind)
     elif position=='field_direction':args['sortBy']=legacy({'a':scalar},'a',kind)
     add('raw_'+position,row,{'$sortArray':args})
    missing={'$arrayElemAt':[{'$zip':{'inputs':[[0],[]],'useLongestLength':True,'defaults':[0,'$$REMOVE']}},0]}
    for value,spec in product([missing,{'$concatArrays':[missing,[None,-1,'x']]},[{'a':missing},{'a':[0]},{'a':[0,None]}],
                             [{'a':missing},{'a':[9,0]},{'a':[0,-1]}]],[1,-1,{'a':1},{'a.1':1}]):
     expr=sort(value,spec)
     for wrapped in [expr,{'$size':expr},{'$map':{'input':expr,'in':{'$type':'$$this'}}}]:add('missing',ROW,wrapped)
    sets=[{'$setUnion':['$v',[]]},{'$setUnion':['$w',[]]},[10,20,30],[]]
    for value,spec in product([sets,sets[::-1],{'$setUnion':['$v','$w']}],[1,-1,{'a':1}]):add('sets',ROW,sort(value,spec))
    return cases


def normalize_set_order(trace, expression, mode):
    # Only these nested values originate from setUnion. The ordinary literal
    # has different membership, so its order and the outer sort stay exact.
    args = expression['$sortArray']
    nested = isinstance(args['input'], list)
    # Scalar set members all have the same missing field key. Sorting that
    # unspecified input order leaves an entirely tied result. Numeric ascending
    # and descending sorts still require exact output order.
    tied_set = args['input'] == {'$setUnion': ['$v', '$w']} and args['sortBy'] == {'a': 1}
    if mode not in ['group', 'group_key'] or not (nested or tied_set):
        return trace
    result = []
    for event in trace:
        if event[1] == 'error':
            result.append(event); continue
        documents = []
        for encoded in event[2]:
            row = BSON(bytes.fromhex(encoded)).decode()
            value = row['_id' if mode == 'group_key' else 'r']
            row['_id' if mode == 'group_key' else 'r'] = sorted(value) if tied_set else [
                sorted(item) if isinstance(item, list) and sorted(item) in [[1, 2, 3], [2, 4]] else item
                for item in value]
            documents.append(BSON.encode(row).hex())
        result.append((event[0], event[1], sorted(documents)))
    return result


def expression_sort_array_raw(addresses, client):
    selected = cases(); expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument) as connection:
            db = connection.expression_sort_array_raw; connection.drop_database(db.name); actual = []
            for kind, row, expr, mode in selected:
                db.rows.delete_many({}); db.command({'insert': 'rows', 'documents': [row]})
                trace = observe(db, expr, mode)
                actual.append(normalize_set_order(trace, expr, mode) if kind == 'sets' else trace)
            compare(actual, expected, selected); expected = actual
            connection.drop_database(db.name)
    return len(selected)
