"""Date extraction types, full timestamp range and executor contexts."""
from itertools import product
from bson import BSON, Binary, Code, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from bson.datetime_ms import DatetimeMS
from bulk_write_cases import raw_command

def values():
    return [*[DatetimeMS(v) for v in [-2**63,-62167219200000,-1,0,1,999,1000,951782400123,1609459199999,1615705200000,1636264800000,2**63-1]],
            Timestamp(0,1),Timestamp(1,7),Timestamp(2**32-1,2**32-1),
            *[ObjectId(v) for v in ['000000000000000000000000','123456780000000000000000','ffffffffffffffffffffffff']],
            None,True,'2020-01-01',0,Int64(1),0.5,Decimal128('1'),Binary(b'x'),[],{},Regex('x'),Code('1'),MinKey(),MaxKey(),None]

def capture(address, client, rows=None):
    if rows is None:rows=[]
    operands=values();assert len(operands)==33
    with client(address) as connection:
        db=connection.date_part_value_probe
        connection.drop_database(db.name)
        for index,operator,mode,first in product(range(33),range(15),['field','literal','group','group_key','facet'],[0,101]):
            document={'_id':0,'zero':0,'flag':True}
            if index!=32:document['v']=operands[index]
            db.samples.replace_one({'_id':0},document,upsert=True)
            value=({'$literal':operands[index]} if index!=32 else '$$REMOVE') if mode=='literal' else '$v'
            expression=([{name:value} for name in ['$year','$month','$dayOfMonth','$dayOfWeek','$dayOfYear','$hour','$minute','$second','$millisecond','$week','$isoDayOfWeek','$isoWeek','$isoWeekYear']]+[{'$dateToParts':{'date':value}},{'$dateToParts':{'date':value,'iso8601':True}}])[operator]
            project={'$project':{'_id':0,'r':expression}}
            pipeline=[project]
            if mode=='group':pipeline=[{'$group':{'_id':None,'r':{'$first':expression}}},{'$project':{'_id':0,'r':1}}]
            elif mode=='group_key':pipeline=[{'$group':{'_id':expression}},{'$project':{'_id':0,'r':'$_id'}}]
            elif mode=='facet':pipeline=[{'$facet':{'result':[project]}}]
            command={'aggregate':'samples','pipeline':pipeline,'cursor':{'batchSize':first}}
            case=[index,operator,mode,first]
            row = {'case': case, 'requests': [], 'replies': [], 'trace': []}
            rows.append(row)
            cursor_id = None
            cursor_collection = None
            for _ in range(30):
                row['requests'].append(BSON.encode(command).hex())
                reply = raw_command(address, db.name, command)
                row['replies'].append(reply.raw.hex())
                body = BSON(reply.raw).decode()
                if not body['ok']:
                    if body['code'] == 43:
                        assert cursor_id is not None and body['errmsg'] == f'cursor id {cursor_id} not found'
                        body['errmsg'] = 'cursor id <CURSOR_ID> not found'
                    row['trace'].append(['error', body])
                    if cursor_id is None or body['code'] == 43:
                        break
                else:
                    cursor = body['cursor']
                    cursor_id = cursor['id']
                    assert cursor['ns'].startswith(db.name + '.')
                    cursor_collection = cursor['ns'][len(db.name) + 1:]
                    row['trace'].append([bool(cursor_id), cursor['ns'],
                                         [BSON.encode(d).hex() for d in cursor.get('firstBatch', cursor.get('nextBatch'))]])
                    if not cursor_id:
                        break
                command = {'getMore': cursor_id, 'collection': cursor_collection,
                           'batchSize': max(first, 1)}
            else:
                raise AssertionError(('cursor did not exhaust', row['case']))
        connection.drop_database(db.name)
    return rows

def normalized(rows):
    return [row['trace'] for row in rows]


def observe(rows, reference):
    pass


def date_part_values(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        observe(rows, expected is None)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
