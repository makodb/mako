"""Intermediate string buffer limits and result serialization boundaries."""
from itertools import product
from aggregate_cases import compare
from expression_iteration_cases import observe


def expression_string_resources(addresses, client):
    cases=[]
    for limit, delta, mode, wrapper, consumer in product([16*1024*1024, 125*1024*1024], [-1, 0, 1],
            ['aggregate','projection','group','classic'], ['size','null_first','null_last','wrong_first','wrong_last'], ['size','compare']):
        size=limit+delta; chunks, tail=divmod(size,1024*1024)
        row={'_id':0,'chunk':'x'*(1024*1024),'tail':'y'*tail}
        operands=['$chunk']*chunks+['$tail']
        if wrapper=='null_first':operands.insert(0,None)
        elif wrapper=='null_last':operands.append(None)
        elif wrapper=='wrong_first':operands.insert(0,1)
        elif wrapper=='wrong_last':operands.append(1)
        expr={'$binarySize':{'$concat':operands}} if consumer=='size' else {'$eq':[{'$concat':operands},'']}
        cases.append((limit,delta,mode,wrapper,consumer,row,expr))
    expected=None
    for address in reversed(addresses):
        with client(address,socketTimeoutMS=600000) as connection:
            db=connection.expression_string_resources;connection.drop_database(db.name);actual=[]
            for limit,delta,mode,wrapper,consumer,row,expr in cases:
                db.rows.delete_many({});db.rows.insert_one(row)
                actual.append(observe(db,expr,mode))
            compare(actual,expected,[row[:5] for row in cases]);expected=actual
            connection.drop_database(db.name)
    return len(cases)
