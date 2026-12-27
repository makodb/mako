"""Normalize the catalog UUID in the exact NamespaceExists diagnostic prefix."""
import re
from uuid import UUID
from bson import BSON
from view_creation_cases import normalized as normalize_rows


def normalized(rows,namespace):
    prefix=re.compile(r'^(namespace '+re.escape(namespace)+r' already exists, but with different options: \{ uuid: UUID\(")([0-9a-fA-F-]{36})("\))')
    copies=[]
    for row in rows:
        copy=dict(row);copy['trace']=[]
        for raw in row['trace']:
            reply=BSON(bytes.fromhex(raw)).decode()
            message=reply.get('errmsg')
            if reply.get('code')==48 and isinstance(message,str):
                found=prefix.match(message)
                if found:
                    assert str(UUID(found.group(2)))==found.group(2).lower()
                    reply['errmsg']=message[:found.start(2)]+'<UUID>'+message[found.end(2):]
                    raw=BSON.encode(reply).hex()
            copy['trace'].append(raw)
        copies.append(copy)
    return normalize_rows(copies)
