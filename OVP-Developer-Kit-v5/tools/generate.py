"""Produce the standalone V5 wire schemas from the immutable V4 baseline."""
from pathlib import Path
import copy
import json

KIT = Path(__file__).resolve().parents[1]
BASE = KIT.parent / "OVP-Developer-Kit-v4"
V4 = "4.0.0-draft.1"
V5 = "5.0.0-draft.1"
MAX = 9007199254740991
ID = dict(type="string",pattern="^[a-zA-Z][a-zA-Z0-9_-]*$", maxLength=80)

def save(path, value):
    (KIT / path).write_text(json.dumps(value, indent=2, ensure_ascii=False) + "\n")

def obj(props, required=True):
    return {"type":"object","properties":props,"required":list(props) if required else [],"additionalProperties":False}

def array(item,minimum,maximum):
    return dict(type="array",items=item,minItems=minimum,maxItems=maximum)

def rat(n):
    return obj(dict(n=dict(type="integer",minimum=n,maximum=MAX),d=dict(type="integer",minimum=1,maximum=MAX)))

node = dict(gainDb=dict(type="number",minimum=-96,maximum=24),layout=dict(enum=["stereo","mono"]),
            matrix=array(array(dict(type="number",minimum=-4,maximum=4),2,2),2,2))
route = obj(dict(**node,output=ID),False)
routing = obj(dict(buses=dict(type="object",maxProperties=64,propertyNames=ID,additionalProperties=route),
                   tracks=dict(type="object",propertyNames=ID,additionalProperties=route),master=obj(node,False)),False)
envelope = obj(dict(envelope=obj(dict(id=ID,version={"const":1},weights=array(dict(type="integer",minimum=0,maximum=10000),2,256)))))
extra_ops = [obj(dict(op={"const":"clip.playback"},sequenceId=ID,clipId=ID,sourceIn=rat(0),speed=rat(-MAX))),
             obj(dict(op={"const":"sequence.routing"},sequenceId=ID,routing=routing))]

def update(s, dual):
    if isinstance(s,list):
        for v in s:
            update(v,dual)
        return
    if not isinstance(s,dict):
        return
    if "$id" in s:
        s["$id"] = s["$id"].replace(V4,V5)
    if s.get("const")==V4:
        if dual:
            del s["const"]
            s["enum"]=[V4,V5]
        else:
            s["const"]=V5
    p=s.get("properties",{})
    if "speed" in p and "n" in p["speed"].get("properties",{}):
        p["speed"]=rat(-MAX)
    if {"kind","left","right","before","after"} <= p.keys():
        p["kind"]={"oneOf":[p["kind"],envelope]}
    if {"trackOrder","clips","extensions"} <= p.keys():
        p["extensions"]["properties"]={"ovp.routing":routing}
    if any(op.get("properties",{}).get("op",{}).get("const")=="sequence.time" for op in s.get("oneOf",[])):
        s["oneOf"].extend(copy.deepcopy(extra_ops))
    for v in s.values():
        update(v,dual)

for name in ["project.schema.json","transaction.schema.json","expanded-tools.json","mcp-tools.json",
             "receipt.schema.json","error.schema.json","proposal.schema.json","intent.schema.json",
             "inspector.json","index.schema.json","handoff.schema.json","plugin.schema.json","job-intent.schema.json"]:
    s=json.loads((BASE/"schemas"/name).read_text())
    # The tool catalog carries both document generations. Plugin and job ABIs
    # are independently versioned and have not changed.
    if name in ("project.schema.json","transaction.schema.json","expanded-tools.json","mcp-tools.json"):
        update(s,name in ("expanded-tools.json","mcp-tools.json"))
    save(Path("schemas")/name,s)

p=json.loads((BASE/"fixture/project.json").read_text())
p["schemaVersion"]=V5
save("examples/project.json",p)
tx=json.loads((BASE/"fixture/trim.json").read_text())
tx["apiVersion"]=V5
save("examples/trim.json",tx)
tx.update(transactionId="reverse",description="Start at 7 seconds and play backwards",
          operations=[dict(op="clip.playback",sequenceId="main",clipId="opening",speed=dict(n=-1,d=1),sourceIn=dict(n=7,d=1))])
save("examples/reverse.json",tx)
