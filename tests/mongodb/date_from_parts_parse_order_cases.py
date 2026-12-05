"""Date construction child parsing order with multiple invalid arguments."""
from itertools import product
from bson import BSON
from bson.codec_options import CodecOptions, DatetimeConversion
from bulk_write_cases import raw_command

def operands():
    result=[]
    for calendar in [['year','month','day'],['isoWeekYear','isoWeek','isoDayOfWeek']]:
        fields=calendar+['hour','minute','second','millisecond','timezone']
        for left,right in zip(fields,fields[1:]):
            for reverse,kind in product([False,True],['operator','variable']):
                items=[(left,{'$badLeft':1} if kind=='operator' else '$$BAD_LEFT'),(right,{'$badRight':1} if kind=='operator' else '$$BAD_RIGHT')]
                if reverse:items.reverse()
                arg=dict(items)
                if calendar[0] not in arg:arg[calendar[0]]=2020
                result.append(arg)
    result.extend([
        {'year':{'$badYear':1},'unknown':{'$badUnknown':1}},
        {'unknown':{'$badUnknown':1},'year':{'$badYear':1}},
        {'year':{'$badYear':1},'isoWeek':{'$badIso':1}},
        {'isoWeek':{'$badIso':1},'year':{'$badYear':1}},
        {'isoWeekYear':{'$badIso':1},'month':{'$badMonth':1}},
        {'month':{'$badMonth':1},'isoWeekYear':{'$badIso':1}},
        {'month':{'$badMonth':1},'hour':{'$badHour':1}},
        {'hour':{'$badHour':1},'month':{'$badMonth':1}},
    ])
    assert len(result)==64
    return result

def capture(address, client, rows=None):
    if rows is None:rows=[]
    args=operands()
    with client(address) as connection:
        db=connection.date_from_parts_parse_order_probe
        connection.drop_database(db.name)
        db.rows.insert_one({'_id':0,'v':2020});db.create_collection('empty')
        for index,collection,mode,first in product(range(len(args)),['rows','empty','missing'],['field','group'],[0,101]):
            expression={'$dateFromParts':args[index]}
            pipeline=[{'$project':{'_id':0,'r':expression}}] if mode=='field' else [{'$group':{'_id':None,'r':{'$first':expression}}}]
            command={'aggregate':collection,'pipeline':pipeline,'cursor':{'batchSize':first}}
            case=[index,collection,mode,first]
            row = {'case': case, 'requests': [], 'replies': [], 'trace': []}
            rows.append(row)
            cursor_id = None
            cursor_collection = None
            for _ in range(30):
                row['requests'].append(BSON.encode(command).hex())
                reply = raw_command(address, db.name, command)
                row['replies'].append(reply.raw.hex())
                body = BSON(reply.raw).decode(CodecOptions(datetime_conversion=DatetimeConversion.DATETIME_AUTO))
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


def date_from_parts_parse_orders(addresses, client):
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
