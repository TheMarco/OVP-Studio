"""Read and write AAF composition timelines without fetching referenced media."""
import json
import sys
from fractions import Fraction

sys.path.insert(0, sys.argv[1])
import aaf2


def write(path, doc):
    with aaf2.open(path, "w") as f:
        timeline = doc["compositionMob"]
        comp = f.create.CompositionMob(timeline["name"])
        f.content.mobs.append(comp)
        comp.comments["OVP.Geometry"] = json.dumps(doc["geometry"])
        masters = {}
        for track in timeline["slots"]:
            rate = "{num}/{den}".format(**track["editRate"])
            kind = track["dataDefinition"].lower()
            slot = comp.create_empty_sequence_slot(rate, track["slotID"], kind)
            slot.name = track["slotName"]
            total = 0
            for item in track["segment"]["components"]:
                length = item["length"]
                if item["class"] == "Filler":
                    piece = f.create.Filler(media_kind=kind, length=length)
                else:
                    aid, sid = item["assetId"], item["sourceTrackID"]
                    exact = Fraction(item["sourceIn"]["n"], item["sourceIn"]["d"])
                    residual = exact - item["startTime"] / Fraction(rate)
                    key = (aid, sid, rate, residual)
                    if key not in masters:
                        asset = doc["assets"][aid]
                        source = f.create.SourceMob(asset["name"])
                        f.content.mobs.append(source)
                        source.descriptor = f.create.ImportDescriptor()
                        locator = f.create.NetworkLocator()
                        locator["URLString"].value = asset["uri"]
                        source.descriptor["Locator"].append(locator)
                        src = source.create_empty_slot(rate, kind, 1)
                        master = f.create.MasterMob(asset["name"])
                        f.content.mobs.append(master)
                        master.comments["OVP.Subframe"] = str(residual)
                        master.comments["OVP.Stream"] = json.dumps([aid, sid, asset])
                        ms = master.create_timeline_slot(rate, 1)
                        ms.segment = source.create_source_clip(1, 0, 1, kind)
                        masters[key] = master, src, ms
                    master, src, ms = masters[key]
                    start = item["startTime"]
                    src.segment.length = ms.segment.length = max(ms.segment.length, start + length)
                    piece = master.create_source_clip(1, start, length, kind)
                slot.segment.components.append(piece)
                total += length
            slot.segment.length = total


def read(path):
    tracks, sources, warnings = [], {}, []
    with aaf2.open(path, "r") as f:
        compositions = list(f.content.compositionmobs())
        if not compositions:
            raise ValueError("no AAF composition")
        comp = next(f.content.toplevel(), compositions[0])
        if len(compositions) > 1:
            warnings.append("Only the first primary composition was imported")
        geometry = json.loads(comp.comments["OVP.Geometry"]) if "OVP.Geometry" in comp.comments else {}
        fps = None
        for slot in comp.slots:
            kind = str(slot.media_kind).lower()
            if kind not in ("picture", "sound") or not hasattr(slot, "edit_rate"):
                warnings.append("Skipped unsupported slot " + str(slot.slot_id))
                continue
            rate = Fraction(str(slot.edit_rate))
            if rate <= 0:
                raise ValueError("invalid AAF edit rate")
            if kind == "picture" and not fps:
                fps = rate
            items = []
            tid = ("v" if kind == "picture" else "a") + str(len(tracks) + 1)
            for component in getattr(slot.segment, "components", [slot.segment]):
                length = component.length
                if length is None or length < 0:
                    raise ValueError("unknown AAF segment extent")
                if not length:
                    continue
                clip = isinstance(component, aaf2.components.SourceClip)
                start = component.start if clip else 0
                item = {"OTIO_SCHEMA": "Clip.2" if clip else "Gap.1",
                        "source_range": {"start_time": {"value": start, "rate": float(rate)},
                                         "duration": {"value": length, "rate": float(rate)}}}
                if clip:
                    master = component.mob
                    item["name"] = master.name if master else "Offline"
                    if master and "OVP.Stream" in master.comments:
                        exact = start / rate
                        if "OVP.Subframe" in master.comments:
                            exact += Fraction(master.comments["OVP.Subframe"])
                        sources[f"{tid}_c{len(items)+1}"] = [json.loads(master.comments["OVP.Stream"]),
                                                            exact.numerator, exact.denominator, 1]
                    else:
                        warnings.append("Offline source requires relink: " + item["name"])
                elif not isinstance(component, aaf2.components.Filler):
                    warnings.append("Approximated unsupported segment as a gap: " + type(component).__name__)
                items.append(item)
            tracks.append({"kind":"Audio" if kind == "sound" else "Video",
                           "name":slot.name, "children":items})
        if not tracks:
            raise ValueError("no picture or sound tracks")
        fps = fps or Fraction(geometry.get("fps", "24/1"))
        return {"timeline":{"name":comp.name, "tracks":{"children":tracks},
                            "metadata":{"ovp":geometry}, "global_start_time":{"rate":float(fps)}},
                "fps":[fps.numerator, fps.denominator], "sources":sources, "warnings":warnings}


if sys.argv[2] == "write":
    write(sys.argv[3], json.load(sys.stdin))
else:
    print(json.dumps(read(sys.argv[3])))
