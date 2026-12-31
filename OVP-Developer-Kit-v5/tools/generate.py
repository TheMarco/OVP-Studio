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
    output = KIT / path
    text = json.dumps(value, indent=2, ensure_ascii=False) + "\n"
    if not output.exists() or output.read_text() != text:
        output.write_text(text)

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
conform = obj(dict(op={"const":"sequence.conform"},sequenceId=ID,fps=rat(1),width=dimension,height=dimension))
conform["description"] = "Change the dimensions or frame rate of an existing unlocked edit that no other sequence uses. Round picture boundaries to the nearest new frame, retaining audio samples. Validate first. Collapsed edits or unavailable source handles fail atomically."
favorite = obj(dict(label=dict(type="string",minLength=1,maxLength=256),start=rat(0),end=rat(0)))
library = obj(dict(bin=dict(type="string",maxLength=1024),tags=dict(type="string",maxLength=1024),favorites=array(favorite,0,256)),False)
caption_cue = obj(dict(clipId=ID, start=dict(type="integer",minimum=0,maximum=MAX),
                       length=dict(type="integer",minimum=1,maximum=MAX),
                       text=dict(type="string",minLength=1,maxLength=16384)))
split_point = obj(dict(clipId=ID,at=dict(type="integer",minimum=0,maximum=MAX),rightId=ID))
split_point["properties"]["rightLinkGroup"] = ID
extra_ops = [obj(dict(op={"const":"clip.splitMany"},sequenceId=ID,splits=array(split_point,1,500))),
             obj(dict(op={"const":"clip.shift"},sequenceId=ID,trackId=ID,
                      clipIds=dict(array(ID,1,500),uniqueItems=True),
                      delta={"type":"integer","minimum":-MAX,"maximum":MAX,"not":{"const":0}})),
             obj(dict(op={"const":"caption.style"},sequenceId=ID,trackId=ID,
                      mode=dict(enum=["classic","lower","center","highlight"]),
                      accent=dict(type="string",pattern="^#[0-9a-fA-F]{8}$"))),
             obj(dict(op={"const":"caption.insert"},sequenceId=ID,trackId=ID,styleId=ID,cues=array(caption_cue,1,500))),
             obj(dict(op={"const":"clip.interpolation"},sequenceId=ID,clipId=ID,mode=dict(enum=["blend","sample","flow"]))),
             obj(dict(op={"const":"asset.organize"},assetId=ID,library=library)),
             obj(dict(op={"const":"clip.playback"},sequenceId=ID,clipId=ID,sourceIn=rat(0),speed=rat(-MAX))),
             obj(dict(op={"const":"sequence.routing"},sequenceId=ID,routing=routing)),settings,conform]

descriptor = (KIT.parent / "crates/ovp-domain/src/studio-effects.json").read_bytes()
(KIT / "studio-effects.json").write_bytes(descriptor)
package_hash = sha256(descriptor).hexdigest()
rate = dict(type="number", minimum=0.05, maximum=16)
key = obj(dict(at=dict(type="integer", minimum=-MAX, maximum=MAX), value=rate,
               toNext=dict(enum=["hold", "linear"])))
curve = obj(dict(keys=dict(type="array", minItems=1, items=key)))
warp = obj(dict(type={"const":"core.timewarp"}, version={"const":"1.0.0"}, enabled=dict(type="boolean"),
                params=obj(dict(rate={"oneOf":[rate,curve]})), packageHash={"const":package_hash}))

motion = (KIT.parent / "crates/ovp-domain/src/motion.json").read_bytes()
(KIT/"motion.json").write_bytes(motion)
mask = obj(dict(assetId=ID,streamId=ID,softness=dict(type="integer",minimum=0,maximum=100),
                direction=dict(enum=["normal","mirrorX","mirrorY","rotate180"]),
                invert=dict(type="boolean"),reverse=dict(type="boolean")))

def studio_tools():
    number=dict(type="number")
    frame=dict(type="integer",minimum=0,maximum=MAX)
    flag=dict(type="boolean")
    text=dict(type="string")
    data=dict(type="object")
    key = obj(dict(at=frame,value=number,toNext=dict(enum=["linear","hold"])))
    key["properties"]["generated"] = flag
    known=dict(enum=list(json.loads(motion)["effects"]))
    effects=array(dict(type="object",properties=dict(type=known,params=data),required=["type"],additionalProperties=False),0,128)
    package=obj(dict(manifest=data,source=dict(type="string",minLength=1,maxLength=8192)))
    shader_hash=dict(type="string",pattern="^[0-9a-f]{64}$")
    shader_args=dict(params=data,preset=text,mix=dict(type="number",minimum=0,maximum=1),clipId=ID,effectId=ID,auxClipId=ID)
    def tool(name,description,props,required=()):
        args=obj(dict(projectId=ID,branchId=ID))
        args["properties"].update(sequenceId=ID,**props)
        args["required"].extend(required)
        out=obj(dict(report=data))
        out["properties"].update(revision=frame,transaction=data)
        return dict(name=name,description=description,inputSchema=args,outputSchema=out)
    preview=tool("shader_preview","Render a 320x180 PNG from either a draft package or an approved hash. Frame is a sequence frame with clipId, otherwise a demo frame.",dict(package=package,hash=shader_hash,frame=frame,before=flag,**shader_args))
    return [
        tool("available_actions","Check editing and review options on this cut, optionally for clipId. Returns prerequisites, locked tracks and how to deliver an edit. No action is executed or reserved.",dict(clipId=ID)),
        tool("video_scopes","Measure rendered RGB and luma levels at 1–8 frames of a specific revision. Returns full-resolution 8-bit distributions and warnings.",dict(revision=frame,frames=array(frame,1,8)),["revision","frames"]),
        tool("preview_compare","Compare 1–8 frames on branchId against the same times on targetBranchId. Pin both revisions. Returns pixel differences and a PNG with source, target and amplified difference per row. Checks picture only.",dict(revision=frame,targetBranchId=ID,targetRevision=frame,frames=array(frame,1,8)),["revision","targetBranchId","targetRevision","frames"]),
        tool("shader_list","List approved GPU shaders, package hashes, controls, presets and built-in source examples. See ovp://studio/shaders and ovp://studio/shaders/schema to author a package.",{}),
        tool("shader_validate","Validate a GLSL or WGSL package, returning its hash or diagnostics. No installation.",dict(package=package),["package"]),
        preview,
        tool("shader_submit","Queue a validated package for human review in Motion > Shader Studio. This never installs it. Wait for its hash to appear in shader_list before applying.",dict(package=package),["package"]),
        tool("shader_apply","Compile a shader edit for proposal_stage using an approved hash. Use clipId for a clip effect, effectId to update it, auxClipId for a second input, or start and length for a new layer.",dict(hash=shader_hash,enabled=flag,start=frame,length=frame,**shader_args),["hash"]),
        tool("shader_remove","Compile removal of a shader effect for proposal_stage.",dict(clipId=ID,effectId=ID),["clipId","effectId"]),
        tool("motion_catalog","Discover editable picture effects, defaults, shader tokens, numeric limits, map inputs and title modes. Pass family to resolve report.font.fontHash. OVP Manrope travels with Studio. Use motion_compile, then proposal_stage.",dict(family=text)),
        tool("editor_compile","Compile source ranges, trim, organize, clipboard, notes, captions, scene, sync, ducking, music remix and design edits. Use previewRange command render with start and exclusive end, then status, cancel or clear. Use clipUsage with assetId to find uses across permitted cuts. For ease with curve bezier send controlPoints [x1,y1,x2,y2]. For copyKeyframes use firstKey through lastKey in clip-local picture frames or audio samples. Pass keyframes and keyRate unchanged to pasteKeyframes at a sequence frame. For transition kind mask send mask. For levelAudio use clipId, targetLufs and maxGainDb. Check the report before apply=true. For remixMusic send clipId and target length in frames. Check actualFrames before apply=true. Read the guide. at, sourceIn and exclusive sourceOut are sequence frames. clipIds selects a group. Signed delta is in frames. Report-only unless a transaction is returned. Use proposal_stage for approval.",
            dict(action=dict(enum=["sourceEdit","matchFrame","organize","pasteClips","duplicate","pasteAttributes","slip","roll","slide","closeGap","marker","captions","importCaptions","editCaption","splitCaption","mergeCaption","exportCaptions","captionVisibility","captionStyle","extractRange","detectScenes","stabilize","syncAudio","duckMusic","levelAudio","remixMusic","reviewImport","reviewExport","exportChapters","resolveNote","transcriptSearch","template","ease","animationInfo","copyKeyframes","pasteKeyframes","previewRange","clipUsage","beatCut","angleCut","angleTake","visualSearch","routeAudio","audioMeter","editCompound","compound","unpack","interpolation","mixTrack","interchangeCheck","portrait","transition"]),partId=ID,clipId=ID,clipIds=array(ID,1,500),assetId=ID,assetIds=array(ID,1,500),trackId=ID,videoTrack=ID,audioTrack=ID,
                 command=dict(enum=["render","status","cancel","clear"]),mask=mask,controlPoints=array(dict(type="number",minimum=0,maximum=1),4,4),
                 firstKey=frame,lastKey=frame,keyRate=rat(1),keyframes=array(key,1,100000),
                 frame=frame,samples=frame,limit=frame,busId=ID,output=ID,layout=text,matrix=dict(type="array"),switches=array(obj(dict(at=frame,assetId=ID,sourceIn=frame)),1,500),media=dict(enum=["video","audio","both"]),mode=text,at=frame,sourceIn=frame,sourceOut=frame,linked=flag,fromClipId=ID,category=text,
                 delta=dict(type="integer",minimum=-MAX,maximum=MAX),bin=text,tags=text,favorite=text,removeFavorite=text,label=text,kind=text,markerId=ID,remove=flag,
                 start=frame,end=frame,length=frame,text=text,language=text,keepTimecodes=flag,enabled=flag,format=text,sensitivity=number,strength=number,apply=dict(anyOf=[flag,dict(enum=["markers","split","review"])]),
                 splitFrames=array(frame,0,450),markerFrames=array(frame,0,450),method=text,gainDb=number,pan=number,solo=flag,referenceClap=frame,takeClap=frame,referenceId=ID,voiceId=ID,reductionDb=number,targetLufs=dict(type="number",minimum=-36,maximum=-10),maxGainDb=dict(type="number",minimum=1,maximum=18),attackMs=number,releaseMs=number,maxSeconds=frame,allowStale=flag,resolved=flag,query=text,transcript=data,
                 effectId=ID,param=text,preset=text,curve=text,brand=text,follow=flag,every=frame,name=text),["action"]),
        tool("motion_compile","Compile a layer, title update, karaoke timing, effect, removal, audio link or markers. Returns a validated transaction for proposal_stage. Frames are local for keyframes and karaoke words. For a layer provide optional text and ordered effects. For a link use target effect ID, param, source and low/high.",
            dict(action=dict(enum=["layer","title","karaoke","effect","remove","link","markers"]),clipId=ID,effectId=ID,type=known,params=data,enabled=flag,
                 start=frame,end=frame,length=frame,effects=effects,name=text,text=text,family=text,size=number,color=text,
                 target=ID,param=text,source=dict(enum=["rms","kick","snare","hat","beat","band"]),band=dict(type="integer",minimum=0,maximum=47),
                 low=number,high=number,meter=frame,offset=frame,barsOnly=flag),["action"]),
        tool("music_analyze","Measure the timeline mix. Get BPM, absolute beat frames and sections. Request up to 500 feature frames starting at featureOffset for 50 Hz RMS, drum envelopes and 48 bands.",
             dict(start=frame,end=frame,featureOffset=frame,featureCount=dict(type="integer",minimum=0,maximum=500))),
        tool("music_video_import","Compile claude-music-video edl.json and song.json objects on an empty timeline. Use assets to map source codes or song filename to imported asset IDs. Check report.warnings, then proposal_stage.",
             dict(edl=data,song=data,assets=dict(type="object",additionalProperties=ID),width=dimension,height=dimension),["edl","song"]),
        tool("visual_qc","Review a rendered range [start,end) of up to 3600 frames for black, freeze, flash, text contrast and reading duration. Inspect findings with preview_get_frame.",
             dict(start=frame,end=frame),["start","end"]),
        tool("vision_compile","Track a screen, reframe a picture, keep type clear of faces, segment a subject or apply depth. Return editable changes for proposal_stage. Use a sourceClipId for the underlying footage and clipId for the destination. Coordinates are normalized.",
             dict(action=dict(enum=["track","reframe","avoid","segment","depth"]),clipId=ID,sourceClipId=ID,assetId=ID,streamId=ID,mode=text,window=flag,params=data,quads=dict(type="array"),boxes=dict(type="array"),stride=frame,scale=number,points=array(array(number,2,2),3,24)),["action","clipId"])
    ]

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
    if p.get("op", {}).get("const") == "sequence.time":
        p["mode"]["enum"].append("extract")
    if {"at", "value", "toNext"} <= p.keys():
        p["generated"] = dict(type="boolean")
    kinds={c.get("properties",{}).get("kind",{}).get("const") for c in s.get("oneOf",[])}
    if {"placeholder","asset","sequence","text"} <= kinds:
        s["oneOf"].append(obj(dict(kind={"const":"generator"})))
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
        p["kind"]={"oneOf":[p["kind"],envelope,dict(type="object",required=["spatial"],properties=dict(spatial=dict(enum=["dip","wipe","push","zoom"])),additionalProperties=False),obj(dict(mask=mask))]}
        p["before"]["minimum"]=0
        s["if"]=dict(properties=dict(before={"const":0}))
        s["then"]=dict(properties=dict(kind={"const":"dissolve"}))
    if {"trackOrder","clips","extensions"} <= p.keys():
        p["extensions"]["properties"]={"ovp.routing":routing}
    if any(op.get("properties",{}).get("op",{}).get("const")=="sequence.time" for op in s.get("oneOf",[])):
        # Reuse the local effect definition, including the inlined MCP schema.
        put = next(op for op in s["oneOf"] if op.get("properties",{}).get("op",{}).get("const")=="effect.put")
        placement = obj({k:copy.deepcopy(put["properties"][k]) for k in ("clipId", "effectId", "effect", "index")})
        s["oneOf"].append(obj(dict(op={"const":"effect.putMany"},sequenceId=ID,entries=array(placement,1,500))))
        s["oneOf"].append(obj(dict(op={"const":"clip.require"},sequenceId=ID,clipId=ID)))
        # Entries use the parent sequence. Keep the list closed: it must
        # never admit recursive edits or a track unlock between operations.
        entry_types = []
        for action, name, keys in [
                ("clip.insert", "clip.place", ("clipId", "clip")),
                ("clip.remove", "clip.lift", ("clipId",)),
                ("transition.put", "transition.put", ("transitionId", "transition")),
                ("transition.remove", "transition.remove", ("transitionId",)),
                ("marker.put", "marker.put", ("markerId", "marker")),
                ("marker.remove", "marker.remove", ("markerId",))]:
            fields = next(op["properties"] for op in s["oneOf"]
                          if op.get("properties",{}).get("op",{}).get("const") == action)
            entry_types.append(obj({"op":{"const":name}, **{k:copy.deepcopy(fields[k]) for k in keys}}))
        s["oneOf"].append(obj(dict(op={"const":"sequence.editMany"},sequenceId=ID,
                                    entries=array({"oneOf":entry_types},1,500))))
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
        if tool["name"] == "audio_summary" and name in ("expanded-tools.json","mcp-tools.json"):
            tool["description"] = ("Return measured loudness, silence and speech ranges. "
                "Use a nonempty frame range [startFrame, endFrame): startFrame >= 0, "
                "endFrame <= sequence duration rounded up to frames, "
                "at most ceil(300 * fps) frames (5 minutes) per request.")
        if tool["name"] in ("project_validate","proposal_stage","project_commit"):
            tool["description"] += (' On an empty V5 timeline, put {"op":"sequence.settings","sequenceId":"main",'
                '"fps":{"n":24,"d":1},"width":1920,"height":1080} before clip.insert. Use the actual sequence ID. '
                'For an existing edit, validate sequence.conform with fps, width and height before staging. '
                'It rounds picture edits to the nearest frame and keeps audio on its sample clock. '
                'Never remove the main sequence. MCP reduces timing fractions automatically.')
    if name in ("expanded-tools.json","mcp-tools.json"):
        s["tools"].extend(studio_tools())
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

# Split right to left so both points still address the original clip.
framing = [dict(clipId=name, effectId="framing", index=0,
                effect=dict(type="core.transform",version="1.0.0",enabled=True,
                            params=dict(scale=scale,x=0,y=0,rotation=0)))
           for name,scale in [("middle",1.1),("ending",1.2)]]
save("examples/scene-batches.json",dict(tx,transactionId="three_shots",
     description="Split and frame three shots in one transaction",
     operations=[dict(op="clip.splitMany",sequenceId="main",splits=[
         dict(clipId="opening",at=96,rightId="ending"),
         dict(clipId="opening",at=48,rightId="middle")]),
         dict(op="effect.putMany",sequenceId="main",entries=framing)]))

# The source starts at one second. At 24000/1001 fps the second half
# starts exactly 72 * 1001 / 24000 seconds later.
opening = p["sequences"]["main"]["clips"]["opening"]
save("examples/clip-batches.json", dict(tx, transactionId="swap_halves",
     description="Swap the two 72-frame halves without shifting neighbours",
     operations=[dict(op="sequence.editMany", sequenceId="main", entries=[
         dict(op="clip.lift", clipId="opening"),
         dict(op="clip.place", clipId="later", clip=dict(opening, start=0, length=72, sourceIn=dict(n=4003,d=1000))),
         dict(op="clip.place", clipId="earlier", clip=dict(opening, start=72, length=72))])]))

# A short generator layer exercises V5 without any external font or media dependency.
def motion_effect(name, **params):
    return dict(type="motion."+name, version="1.0.0", enabled=True,
                packageHash=sha256(motion).hexdigest(),params=params)

clip = dict(name="Pulse",trackId="lights",source=dict(kind="generator"),
            start=0,length=48,sourceIn=dict(n=0,d=1),speed=dict(n=1,d=1),enabled=True,
            effects=dict(plate=motion_effect("background",kind="grid"),
                         tone=motion_effect("shader",program="rgb time sin 0.4 mul 0.6 add mul"),
                         screen=motion_effect("blend",mode="screen",mix=0.5)),
            effectOrder=["plate","tone","screen"])
tx.update(transactionId="pulse",description="Screen a pulsing grid over the shot",operations=[
    dict(op="track.add",sequenceId="main",trackId="lights",index=1,
         track=dict(name="Light",kind="video",locked=False,enabled=True)),
    dict(op="clip.insert",sequenceId="main",clipId="pulse",clip=clip,mode="place")])
save("examples/motion.json",tx)

# Standalone, silent demo. All layers are editable and have no media paths.
show=copy.deepcopy(p)
show.update(projectId="afterglow",name="Afterglow",revision=0,assets={},styles={},requiredFeatures=["studio.motion"])
main=show["sequences"]["main"]
main.update(name="Afterglow",width=960,height=540,fps=dict(n=24,d=1),clips={},trackOrder=[],tracks={},markers={},transitions={})
font=sha256((KIT.parent/"crates/ovp-plan/native/Manrope-Bold.ttf").read_bytes()).hexdigest()

def animate(*points):
    return {"keys":[dict(at=f,value=v,toNext="linear") for f,v in points]}

def layer(name,effects,text="",size=18,color="#FFFFFFFF"):
    tid="v"+str(len(main["tracks"])+1)
    main["tracks"][tid]=dict(name=name,kind="video",enabled=True,locked=False)
    main["trackOrder"].append(tid)
    src=dict(kind="generator")
    if text:
        show["styles"][tid]=dict(family="OVP Manrope",fontHash=font,sizePx=size,rgba=color,align="center")
        src=dict(kind="text",text=text,styleId=tid)
    main["clips"][name.lower()]=dict(name=name,trackId=tid,start=0,length=96,source=src,
        sourceIn=dict(n=0,d=1),speed=dict(n=1,d=1),enabled=True,effectOrder=list(effects),effects=effects)

layer("Horizon",dict(field=motion_effect("background",kind="plasma",color="#090820FF",accent="#331986FF",speed=0.9,scale=5),
    ribbon=motion_effect("shader",program="rgb 0.72 0.052 0.022 vec3 y x 4 mul time add sin 0.23 mul add 0.53 sub abs 3.6 mul invert saturate a mul mix",a=0.96),
    ripple=motion_effect("camera",shockwave=0.95,radius=animate((0,0),(44,0.75),(45,0),(95,0.77)))))
layer("Dust",dict(stars=motion_effect("graphic",kind="particles",width=1,height=1,count=106,color="#FFCF9EEC",accent="#E9FBFFEE",seed=7),
                  light=motion_effect("blend",mode="screen",mix=0.48)))
layer("Signature",dict(style=motion_effect("type",mode="plain",tracking=38,y=0.285)),"OVP   /   MOTION STUDY",16)
layer("Afterglow",dict(style=motion_effect("type",mode="rise",tracking=animate((0,-3),(95,8)),
                      progress=animate((0,0),(21,1)),amount=0.56,y=0.47,maxWidth=0.86)),"AFTERGLOW",118)
layer("Backing",dict(ink=motion_effect("background",color="#0D0A25DE"),mask=motion_effect("mask",shape="rectangle",width=0.338,height=0.087,y=0.68,feather=0)))
layer("Words",dict(style=motion_effect("type",mode="karaoke",words=[[24,42],[42,51],[51,71],[71,96]],
      accent="#FFE557FF",y=0.68,tracking=15)),"LET THE LIGHT IN",24,"#E7DDFFFF")
layer("Finish",dict(master=motion_effect("adjustment"),film=motion_effect("finish",bloom=0.07,vignette=0.68,halation=0.07,grain=0.024)))
for i,f in enumerate(range(0,96,12)):
    main["markers"][f"music_beat_{i}"]=dict(kind="note",label=f"Beat {i+1}" if i%4 else f"Bar {1+i//4}",frame=f,length=0)
(KIT/"examples/motion/Afterglow.ovp").mkdir(parents=True,exist_ok=True)
save("examples/motion/Afterglow.ovp/project.json",show)
