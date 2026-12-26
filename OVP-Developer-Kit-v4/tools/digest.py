"""Reference JSON canonicalization for the bounded OVP data model. Cross-test with Node."""
from datetime import datetime,timezone
import json,math,hashlib
from decimal import Decimal
def now():return datetime.now(timezone.utc).isoformat(timespec='microseconds').replace('+00:00','Z')
def canonical(v):
    if isinstance(v,dict):
        return '{'+','.join(canonical(k)+':'+canonical(v[k]) for k in sorted(v,key=lambda s:s.encode('utf-16-be')))+'}'
    if isinstance(v,list):return '['+','.join(map(canonical,v))+']'
    if isinstance(v,float):
        if not math.isfinite(v): raise ValueError('Nonfinite')
        if v==0:return '0'
        s=repr(v)
        if 1e-6<=abs(v)<1e21:
            s=format(Decimal(s),'f')
            return s.rstrip('0').rstrip('.') if '.' in s else s
        if 'e' in s:
            a,b=s.split('e')
            return a+'e'+format(int(b),'+d')
    return json.dumps(v,allow_nan=False,ensure_ascii=False)
def digest(body):return hashlib.sha256(canonical(body).encode('utf8')).hexdigest()
