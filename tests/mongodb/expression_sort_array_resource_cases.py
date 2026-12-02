"""Comparator BSON conversion limits, including exact buffer boundaries."""
from itertools import product
from bson import BSON
from expression_iteration_cases import observe
from aggregate_cases import compare

def cases():
    cases=[]
    for depth, count, spec, mode in product([0,99,100,101,149,150,151,199,200,201,999],[1,2],[1,{'key':1}],['aggregate','group']):
     value={'$reduce':{'input':{'$range':[0,'$n']},'initialValue':'$v','in':{'a':'$$value'}}}
     expr={'$isArray':{'$sortArray':{'input':[value]*count,'sortBy':spec}}}
     cases.append(('depth',depth,count,spec,mode,{'_id':0,'n':depth,'v':1},expr))
    for size, count, spec, mode in product([15,16,17,31,32,63,64],[1,2],[1,{'key':1}],['aggregate','group']):
     value={'payload':['$v']*size,'key':1}
     expr={'$isArray':{'$sortArray':{'input':[value]*count,'sortBy':spec}}}
     cases.append(('bytes',size,count,spec,mode,{'_id':0,'v':'x'*(1024*1024)},expr))
    return cases


def exact_cases():
    cases = []
    for limit, offset, shape, count, mode in product([16*1024*1024+16*1024, 125*1024*1024], [-1, 0, 1], ['object', 'array'], [1, 2], ['aggregate', 'group']):
        target = limit+offset; chunks = target//(1024*1024)-1
        empty = ['']*(chunks+1)
        template = {'key': 0, 'payload': empty} if shape == 'object' else {'': empty}
        tail = target-len(BSON.encode(template))-chunks*1024*1024
        row = {'_id': 0, 'chunk': 'x'*(1024*1024), 'tail': 'y'*tail}
        payload = ['$chunk']*chunks+['$tail']
        value = {'key': 0, 'payload': payload} if shape == 'object' else payload
        expr = {'$isArray': {'$sortArray': {'input': [value]*count, 'sortBy': {'key': 1}}}}
        cases.append((shape, target, count, {'key': 1}, mode, row, expr))
    return cases


def run(addresses, client, name, selected):
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection[name]; connection.drop_database(db.name); actual = []
            for kind, size, count, spec, mode, row, expr in selected:
                db.rows.delete_many({}); db.rows.insert_one(row)
                actual.append(observe(db, expr, mode))
            compare(actual, expected, [(r[0], r[1], r[2], r[3], r[4]) for r in selected]); expected = actual
            connection.drop_database(db.name)
    return len(selected)


def expression_sort_array_resources(addresses, client):
    return run(addresses, client, 'expression_sort_array_resources', cases())


def expression_sort_array_exact_sizes(addresses, client):
    return run(addresses, client, 'expression_sort_array_exact_sizes', exact_cases())
