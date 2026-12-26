"""Produce the standalone V5 wire schemas from the immutable V4 baseline."""
from pathlib import Path
import copy
from hashlib import sha256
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
dimension = dict(type="integer",minimum=16,maximum=16384)
settings = obj(dict(op={"const":"sequence.settings"},sequenceId=ID,fps=rat(1)))
settings["properties"].update(width=dimension, height=dimension)
settings["dependentRequired"]={"width":["height"],"height":["width"]}
settings["description"]="Set the frame rate and optionally the canvas size of an empty, unlocked, unnested sequence before inserting clips. Keep the existing sequence ID."
extra_ops = [obj(dict(op={"const":"clip.playback"},sequenceId=ID,clipId=ID,sourceIn=rat(0),speed=rat(-MAX))),
             obj(dict(op={"const":"sequence.routing"},sequenceId=ID,routing=routing)),settings]

descriptor = (KIT.parent / "crates/ovp-domain/src/studio-effects.json").read_bytes()
(KIT / "studio-effects.json").write_bytes(descriptor)
package_hash = sha256(descriptor).hexdigest()
rate = dict(type="number", minimum=0.05, maximum=16)
key = obj(dict(at=dict(type="integer", minimum=-MAX, maximum=MAX), value=rate,
               toNext=dict(enum=["hold", "linear"])))
curve = obj(dict(keys=dict(type="array", minItems=1, items=key)))
warp = obj(dict(type={"const":"core.timewarp"}, version={"const":"1.0.0"}, enabled=dict(type="boolean"),
                params=obj(dict(rate={"oneOf":[rate,curve]})), packageHash={"const":package_hash}))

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
    # Give the registered time map one unambiguous branch of the effect union.
    for choice in s.get("oneOf", []):
        props = choice.get("properties", {})
        excluded = props.get("type", {}).get("not", {}).get("enum", [])
        if "packageHash" in props and "core.opacity" in excluded:
            excluded.append("core.timewarp")
            s["oneOf"].append(copy.deepcopy(warp))
            break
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
    for tool in s.get("tools", []):
        if tool["name"] in ("project_validate","proposal_stage","project_commit"):
            tool["description"] += (' On an empty V5 timeline, put {"op":"sequence.settings","sequenceId":"main",'
                '"fps":{"n":24,"d":1},"width":1920,"height":1080} before clip.insert. Use the actual sequence ID. '
                'Never remove the main sequence. MCP reduces timing fractions automatically.')
    if name == "inspector.json":
        s["core.timewarp"] = dict(version="1.0.0",target="video",packageHash=package_hash,
            controls=dict(rate=dict(min=0.05,max=16,default=1,step=0.05,unit="×")))
    save(Path("schemas")/name,s)

# Each sidecar is self-contained. Move project definitions to the document
# root so references inside history.root resolve without network retrieval.
def sidecar(name, schema):
    save(f"schemas/{name}.schema.json", {"$schema":"https://json-schema.org/draft/2020-12/schema",
         "$id":f"urn:ovp:{name}:1", **schema})

digest = dict(type="string", pattern="^[a-f0-9]{64}$", minLength=64, maxLength=64)
integer = dict(type="integer", minimum=0, maximum=MAX)
version = {"const":1}
sidecar("collection", obj(dict(version=version,schemaVersion={"const":V5},exportedRevision=integer,
    mediaFiles=integer,includesHistory=dict(type="boolean"),
    runtimeDependencies=dict(type="array",uniqueItems=True,items=dict(type="string",minLength=1)))))
sequence = obj(dict(meta=digest,clips=array({"oneOf":[digest,dict(type="null")]},16,16)))
sidecar("segment-index", obj(dict(format={"const":"ovp-segments"},version=version,snapshot=digest,meta=digest,
    sequences=dict(type="object",propertyNames=ID,additionalProperties=sequence))))
project = json.loads((KIT / "schemas/project.schema.json").read_text())
defs = project.pop("$defs", {})
for k in ("$schema", "$id"):
    project.pop(k,None)
branch = obj(dict(projectId=ID,branchId=ID,baseRevision=integer,headRevision=integer,
    author=dict(type="string"),status=dict(enum=["active","merged","abandoned"])))
branch["properties"].update(parentBranch=ID,runId=ID)
slot = dict(type="array",maxItems=1)
patch = dict(type="array",prefixItems=[dict(type="string",pattern="^/"),slot,slot],
             minItems=3,maxItems=3)
change = obj(dict(rev=integer,parent=integer,branch=ID,patches=dict(type="array",items=patch),
    digest=digest,timestamp=dict(type="string",format="date-time")))
change["properties"]["step"] = dict(type=["boolean","null"])
history = obj(dict(version=version,root=project,branches=dict(type="array",minItems=1,items=branch),
    changes=dict(type="array",items=change)))
history["$defs"] = defs
sidecar("history",history)

p=json.loads((BASE/"fixture/project.json").read_text())
p["schemaVersion"]=V5
save("examples/project.json",p)
tx=json.loads((BASE/"fixture/trim.json").read_text())
tx["apiVersion"]=V5
save("examples/trim.json",tx)
tx.update(transactionId="reverse",description="Start at 7 seconds and play backwards",
          operations=[dict(op="clip.playback",sequenceId="main",clipId="opening",speed=dict(n=-1,d=1),sourceIn=dict(n=7,d=1))])
save("examples/reverse.json",tx)

effect = dict(type="core.timewarp",version="1.0.0",enabled=True,packageHash=package_hash,
              params=dict(rate=dict(keys=[dict(at=0,value=1,toNext="linear"),dict(at=48,value=0.5,toNext="hold")])))
tx.update(transactionId="ramp",description="Ease the opening to half speed over 48 frames",
          operations=[dict(op="effect.put",sequenceId="main",clipId="opening",effectId="ramp",index=0,effect=effect)])
save("examples/timewarp.json",tx)
