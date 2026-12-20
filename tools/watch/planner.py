"""Bounded user-request grammar. Unsupported natural language abstains, never emits SQL."""
from __future__ import annotations
import json
import re
from generic.catalog import date,normalize

OP={"=":"eq","!=":"ne",">":"gt",">=":"gte","<":"lt","<=":"lte"}
HEAD=re.compile(r"Find documents where (.+) as of ([0-9]{4}-[0-9]{2}-[0-9]{2})",re.DOTALL)
PRED=re.compile(r'([A-Za-z_][A-Za-z0-9_.-]*)\s*(>=|<=|!=|=|>|<)\s*("(?:[^"\\]|\\.)*"|[^\s]+)')


def parse_request(text,schema_id,schema_version,fields):
    clarify={"status":"clarification_required",
             "message":"Specify known fields, explicit units, supported AND comparisons, and an exact as-of date."}
    if not isinstance(text,str) or len(text)>4096:
        return clarify
    matched=HEAD.fullmatch(text.strip())
    if matched is None:
        return clarify
    body,as_of=matched.groups()
    predicates=[]
    offset=0
    try:
        date(as_of)
        while offset<len(body):
            m=PRED.match(body,offset)
            if m is None:
                return clarify
            field,symbol,token=m.groups()
            spec=fields[field]
            kind=spec["type"]
            op=OP[symbol]
            if kind in ("boolean","string") and op not in ("eq","ne"):
                return clarify
            offset=m.end()
            unit=spec.get("unit")
            if unit is not None:
                suffix=" "+unit
                if not body.startswith(suffix,offset):
                    return clarify
                offset+=len(suffix)
            if kind=="string":
                if not token.startswith('"'):
                    return clarify
                value=json.loads(token)
            elif kind=="boolean":
                if token not in ("true","false"):
                    return clarify
                value=token=="true"
            elif kind=="integer":
                if not re.fullmatch(r"-?[0-9]+",token):
                    return clarify
                value=int(token)
            else:
                value=token
            value=normalize(spec,value,unit)
            predicate={"field":field,"op":op,"value":value}
            if unit is not None:
                predicate["unit"]=unit
            predicates.append(predicate)
            if len(predicates)>16:
                return clarify
            if offset==len(body):
                break
            if not body.startswith(" AND ",offset):
                return clarify
            offset+=5
            if offset==len(body):
                return clarify
        if not predicates:
            return clarify
    except (KeyError,ValueError,TypeError):
        return clarify
    return {"status":"typed_plan","plan":{"schema_id":schema_id,"schema_version":schema_version,
            "as_of":as_of,"predicates":predicates}}
