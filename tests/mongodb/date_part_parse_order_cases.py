"""Date-part argument validation, parse order and empty sources."""
from itertools import product
from bson import BSON
from bson.datetime_ms import DatetimeMS
from bulk_write_cases import raw_command
from expression_unary_cases import PARSER_OPERANDS

def operands():
    date={'$badDate':1};zone={'$badZone':1};iso={'$badIso':1}
    args=[{'date':date,'timezone':zone},{'timezone':zone,'date':date},
      {'date':date,'timezone':zone,'iso8601':iso},{'iso8601':iso,'timezone':zone,'date':date},
      {'date':date,'iso8601':iso},{'iso8601':iso,'date':date},
      {'date':'$v','timezone':zone,'iso8601':iso},{'iso8601':iso,'timezone':zone,'date':'$v'},
      {'date':'$$BAD_DATE','timezone':'$$BAD_ZONE'}, {'timezone':'$$BAD_ZONE','date':'$$BAD_DATE'},
      {'date':{'$size':[]},'timezone':{'$add':'$'}}, {'timezone':{'$add':'$'},'date':{'$size':[]}},
      {'date':date,'timezone':zone,'unknown':1},{'unknown':1,'date':date,'timezone':zone},
      {'date':{'$divide':[1,0]},'timezone':{'$size':1}},
      {'timezone':{'$size':1},'date':{'$divide':[1,0]}}]
    return args
PARSER_OPERANDS=operands()

def capture(address, client, rows=None):
    if rows is None:rows=[]
    assert len(PARSER_OPERANDS)==16
    with client(address) as connection:
        db=connection.date_part_parse_order_probe
        connection.drop_database(db.name)
        db.rows.insert_one({'_id':0,'v':DatetimeMS(951782400123),'tz':'America/New_York','flag':True});db.create_collection('empty')
        for operator,index,collection,mode,first in product(['$year','$month','$dayOfMonth','$dayOfWeek','$dayOfYear','$hour','$minute','$second','$millisecond','$week','$isoDayOfWeek','$isoWeek','$isoWeekYear','$dateToParts'],range(16),['rows','empty','missing'],['field','group'],[0,101]):
            expression={operator:PARSER_OPERANDS[index]}
            pipeline=[{'$project':{'_id':0,'r':expression}}] if mode=='field' else [{'$group':{'_id':None,'r':{'$first':expression}}}]
            command={'aggregate':collection,'pipeline':pipeline,'cursor':{'batchSize':first}}
            case=[operator,index,collection,mode,first]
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


def date_part_parse_orders(addresses, client):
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
