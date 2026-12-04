from itertools import product
from bson import Int64

def requests():
    largest=2**63-1
    options=[{'limit':Int64(largest)},{'skip':Int64(largest)},
        {'skip':Int64(largest),'limit':Int64(largest)},
        {'skip':Int64(largest),'limit':1},{'skip':Int64(largest-1),'limit':2},
        {'skip':1,'limit':Int64(largest)},{'skip':2,'limit':Int64(largest-1)},
        {'skip':Int64(2**31),'limit':Int64(2**31)}]
    for collection,level,option in product(['missing','empty','rows'],
            ['queryPlanner','executionStats','allPlansExecution'],options):
        yield [collection,level,repr(option)],{'explain':{'find':collection,
            'sort':{'a':1},'hint':{'$natural':1},**option},'verbosity':level}

def setup(db):
    db.create_collection('empty')
    db.rows.insert_many([{'_id':i,'a':i%4} for i in range(11)])


def observe(rows,reference):pass


def explain_sort_bounds(addresses,client):
    from explain_sort_cases import check
    return check(addresses,client,list(requests()),observe,setup)
