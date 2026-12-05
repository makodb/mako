"""Date extraction types, full timestamp range and executor contexts."""
from itertools import product
from bson import BSON, Binary, Code, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from bson.datetime_ms import DatetimeMS
from bson.codec_options import CodecOptions, DatetimeConversion
from bulk_write_cases import raw_command

def values():
    return [None,True,False,0,1,-1,12,13,31,32,53,54,59,60,999,1000,9999,10000,
            -32769,-32768,32767,32768,Int64(-2**63),Int64(2**63-1),1.0,1.5,
            float('nan'),float('inf'),float('-inf'),Decimal128('1'),Decimal128('1.5'),
            Decimal128('NaN'),Decimal128('Infinity'),'1',DatetimeMS(0),[],{},Binary(b'x'),
            Timestamp(1,1),ObjectId('000000000000000000000000'),None]

FIELDS=['year','month','day','hour','minute','second','millisecond','isoWeekYear','isoWeek','isoDayOfWeek']

def capture(address, client, rows=None):
    if rows is None:rows=[]
    operands=values();assert len(operands)==41
    with client(address) as connection:
        db=connection.date_from_parts_value_probe
        connection.drop_database(db.name)
        for index,operator,mode,first in product(range(41),range(10),['field','literal','group','group_key'],[0,101]):
            document={'_id':0,'zero':0,'flag':True}
            if index!=40:document['v']=operands[index]
            db.samples.replace_one({'_id':0},document,upsert=True)
            value=({'$literal':operands[index]} if index!=40 else '$$REMOVE') if mode=='literal' else '$v'
            field=FIELDS[operator]
            argument={'isoWeekYear' if field.startswith('iso') else 'year':2020}
            argument[field]=value
            expression={'$dateFromParts':argument}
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


def date_from_parts_values(addresses, client):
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
