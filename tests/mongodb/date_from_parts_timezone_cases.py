"""Date extraction types, full timestamp range and executor contexts."""
from itertools import product
from bson import BSON, Binary, Code, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from bson.datetime_ms import DatetimeMS
from bson.codec_options import CodecOptions, DatetimeConversion
from bulk_write_cases import raw_command

def values():
    normal=[(1,1,1,0,0,0,0),(9999,12,31,23,59,59,999),(2020,2,29,12,30,45,123),
      (2019,2,29,0,0,0,0),(2000,0,0,-1,-60,-1,-1),
      (2021,3,14,1,59,59,999),(2021,3,14,2,0,0,0),(2021,3,14,2,30,0,0),(2021,3,14,3,0,0,0),
      (2021,11,7,0,59,59,999),(2021,11,7,1,0,0,0),(2021,11,7,1,30,0,0),(2021,11,7,2,0,0,0),
      (2021,10,3,2,0,0,0),(2021,10,3,2,15,0,0),(2021,10,3,2,30,0,0),
      (2011,12,30,12,0,0,0),(1972,1,7,0,0,0,0),(1972,1,7,0,30,0,0),(1972,1,7,0,45,0,0),
      (2020,32767,1,0,0,0,0),(2020,-32768,1,0,0,0,0)]
    fields=['year','month','day','hour','minute','second','millisecond']
    result=[dict(zip(fields,parts,strict=True)) for parts in normal]
    result += [{'isoWeekYear':2020,'isoWeek':53,'isoDayOfWeek':7},
               {'isoWeekYear':2021,'isoWeek':0,'isoDayOfWeek':0},
               {'isoWeekYear':1,'isoWeek':1,'isoDayOfWeek':1},
               {'isoWeekYear':9999,'isoWeek':53,'isoDayOfWeek':7}]
    return result

def zones():
    return [None,'UTC','Etc/UTC','GMT','America/New_York','Europe/London','Europe/Berlin',
            'Asia/Kolkata','Australia/Lord_Howe','Pacific/Apia','Africa/Monrovia',
            '+00','-00','+05:45','-0330','+99:99','-99:99']

def capture(address, client, rows=None):
    if rows is None:rows=[]
    operands=values();timezones=zones();assert len(operands)==26 and len(timezones)==17
    with client(address) as connection:
        db=connection.date_from_parts_timezone_probe
        connection.drop_database(db.name)
        for index,zone,mode,binding,first in product(range(26),range(17),['field','group','group_key'],['constant','field'],[0,101]):
            document={'_id':0,'zero':0,'flag':True,'tz':timezones[zone]}
            document.update(operands[index])
            db.samples.replace_one({'_id':0},document,upsert=True)
            parts={key:({'$literal':value} if binding=='constant' else '$'+key) for key,value in operands[index].items()}
            parts['timezone']={'$literal':timezones[zone]} if binding=='constant' else '$tz'
            expression={'$dateFromParts':parts}
            project={'$project':{'_id':0,'r':expression}}
            pipeline=[project]
            if mode=='group':pipeline=[{'$group':{'_id':None,'r':{'$first':expression}}},{'$project':{'_id':0,'r':1}}]
            elif mode=='group_key':pipeline=[{'$group':{'_id':expression}},{'$project':{'_id':0,'r':'$_id'}}]
            elif mode=='facet':pipeline=[{'$facet':{'result':[project]}}]
            command={'aggregate':'samples','pipeline':pipeline,'cursor':{'batchSize':first}}
            case=[index,zone,mode,binding,first]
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


def date_from_parts_timezones(addresses, client):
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
