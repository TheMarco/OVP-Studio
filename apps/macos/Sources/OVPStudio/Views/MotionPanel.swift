import SwiftUI
import UniformTypeIdentifiers

/// A shared catalog supplies the controls. StudioStore submits a single undoable edit.
struct MotionPanel: View {
    @Bindable var store: StudioStore
    @State private var definitions: [String:[String:Any]] = [:]
    @State private var busy = false
    @State private var message = ""
    @State private var title = ""
    @State private var family = "OVP Manrope"
    @State private var replacement = ""
    @State private var pointSize = 72.0
    @State private var ink = "#FFFFFFFF"
    @State private var frames = 96
    @State private var effect = "motion.finish"
    @State private var graphic = "badge"
    @State private var findings: [[String:Any]] = []
    @State private var meter = 4
    @State private var band = 8
    @State private var low = 0.0
    @State private var high = 1.0
    @State private var stride = 3
    @State private var source = ""
    @State private var corners = "[[0.2,0.2],[0.8,0.2],[0.8,0.8],[0.2,0.8]]"

    private func run(_ request: [String:Any]) {
        busy = true
        message = ""
        store.motionRequest(request) { report in
            busy = false
            if let error = report["error"] as? String { message = error; return }
            if let effects = report["effects"] as? [String:[String:Any]] { definitions = effects; return }
            if let issues = report["findings"] as? [[String:Any]] {
                findings = issues
                message = "\(issues.count) findings in checked range"
            } else if let bpm = report["bpm"] as? Double, let grid = report["beats"] as? [Int] {
                message = String(format:"%.1f BPM · %d beats",bpm,grid.count)
            } else if let words = report["wordCount"] as? Int {
                message = String(words) + ((report["onGrid"] as? Bool == true) ? " words timed to beats" : " words spaced evenly across the clip")
            } else if let shots = report["shots"] as? Int {
                message = "\(shots) editable shots imported"
            } else if let gaps = report["missingLocalFrames"] as? [Int], !gaps.isEmpty {
                message = "Review \(gaps.count) missed tracking samples"
            } else { message = report["applied"] as? Bool == true ? "Applied to timeline" : "" }
            if let warnings = report["warnings"] as? [String], !warnings.isEmpty {
                message += "\n" + warnings.joined(separator:"\n")
            }
        }
    }
    private func layer(_ name:String, _ effects:[[String:Any]], text:String? = nil) {
        var args:[String:Any] = ["action":"layer","start":store.currentFrame,"length":frames,"name":name,"effects":effects]
        if let text { args["text"] = text; args["family"] = family; args["size"] = pointSize; args["color"] = ink }
        run(args)
    }
    private func selection(_ action:String,_ extra:[String:Any] = [:]) {
        guard let cid = store.selectedClipId else {return}
        var request = extra
        request["clipId"] = cid
        request["action"] = action
        run(request)
    }
    private func loadCut() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.json]
        panel.message = "Choose edl.json next to song.json. Import the footage and soundtrack into the bin first."
        guard panel.runModal() == .OK, let url = panel.url else { return }
        do {
            let edl = try JSONSerialization.jsonObject(with:Data(contentsOf:url))
            let song = try JSONSerialization.jsonObject(with:Data(contentsOf:url.deletingLastPathComponent().appendingPathComponent("song.json")))
            run(["action":"import","edl":edl,"song":song])
        } catch { message = error.localizedDescription }
    }

    var body: some View {
        ScrollView {
            VStack(alignment:.leading, spacing:12) {
                if busy { ProgressView("Working…").controlSize(.small) }
                if !message.isEmpty { Text(message).textSelection(.enabled).foregroundStyle(StudioTheme.studioCyan) }
                Button { store.showShaderSheet = true } label: {
                    Label("Shader Studio…", systemImage: "wand.and.stars")
                }
                .help("Browse, preview and install shaders or review a package from an agent")
                .helpSpotlight("shaders")
                GroupBox("Music & review") { music }
                GroupBox("New layer at playhead") { layers }
                if let c = store.selectedClip, store.sequence?.tracks[c.trackId]?.kind != "audio" {
                    GroupBox(c.name) { stack(c) }
                    GroupBox("Picture analysis") { vision(c) }.helpSpotlight("vision-setup")
                } else {
                    GroupBox("Picture analysis") {
                        Text("Select a title or video clip to add effects and tracking.").foregroundStyle(.secondary)
                    }.helpSpotlight("vision-setup")
                }
            }
            .controlSize(.small).font(.system(size:11)).padding(10)
            .disabled(busy)
        }
        .onAppear { if definitions.isEmpty { run(["action":"catalog"]) } }
    }
    private var music: some View {
        VStack(alignment:.leading, spacing:8) {
            HStack {
                Button("Analyze mix") { run(["action":"music"]) }.helpSpotlight("motion-analyze")
                Button("Mark beats") { run(["action":"markers","meter":meter]) }.helpSpotlight("motion-mark")
                Stepper("\(meter) / bar",value:$meter,in:1...16)
            }
            Picker("Snap",selection:$store.beatSnap) {
                ForEach(["Off","Beats","Bars"],id:\.self) { Text($0) }
            }.pickerStyle(.segmented).helpSpotlight("motion-snap")
            HStack {
                Button("Check next 240 frames") { run(["action":"qc","start":store.currentFrame,"end":store.currentFrame+240]) }.helpSpotlight("motion-check")
                Button("Import EDL…",action:loadCut).helpSpotlight("motion-edl")
            }
            ForEach(findings.indices,id:\.self) { i in
                let issue = findings[i]
                let f = (issue["start"] as? NSNumber)?.int64Value ?? 0
                Button("f\(f) · \(issue["detail"] as? String ?? "")") { store.seek(to:f) }
                    .buttonStyle(.link).multilineTextAlignment(.leading)
            }
        }.frame(maxWidth:.infinity,alignment:.leading).padding(5)
    }
    private var layers: some View {
        VStack(alignment:.leading,spacing:7) {
            HStack { TextField("Duration",value:$frames,format:.number).frame(width:64); Text("frames") }.helpSpotlight("motion-duration")
            HStack {
                TextField("Title or lyric",text:$title)
                Button("Add title") { layer(title,[["type":"motion.type"]],text:title) }.disabled(title.isEmpty)
            }.helpSpotlight("motion-title")
            HStack {
                TextField("Font family",text:$family)
                TextField("Size",value:$pointSize,format:.number).frame(width:48)
                TextField("#RRGGBBAA",text:$ink).frame(width:84)
            }.helpSpotlight("motion-font")
            HStack {
                Picker("Shape",selection:$graphic) {
                    ForEach(["badge","bubble","lowerThird","endCard","arrow","diagram","bars","particles"],id:\.self){Text($0)}
                }
                Button("Add") { layer(graphic,[["type":"motion.graphic","params":["kind":graphic]]]) }
            }.helpSpotlight("motion-graphic")
            HStack {
                Button("Background") { layer("Background",[["type":"motion.background"]]) }.helpSpotlight("motion-background")
                Button("Adjustment") { layer("Adjustment",[["type":"motion.adjustment"],["type":"motion.finish"]]) }.helpSpotlight("motion-adjustment")
            }
        }.padding(5)
    }

    private func stack(_ c:ClipModel)->some View {
        VStack(alignment:.leading,spacing:9) {
            if let text = c.source.text {
                Button("Time words to beats") { selection("karaoke") }.helpSpotlight("motion-karaoke")
                    .help("Use marked beats, or spread words evenly if there are too few beats.")
                TextField("Edit title",text:$replacement).helpSpotlight("motion-edit").onAppear { replacement=text }
                    .onChange(of:text){_,v in replacement=v}
                HStack {
                    Button("Update text"){selection("title",["text":replacement])}.disabled(replacement.isEmpty)
                    Button("Use font settings"){selection("title",["family":family,"size":pointSize,"color":ink])}.helpSpotlight("motion-font-apply")
                }
            }
            HStack {
                Picker("Effect",selection:$effect) {
                    ForEach(definitions.keys.sorted().filter{!["motion.link","motion.adjustment","motion.depth"].contains($0)},id:\.self) { k in
                        Text(definitions[k]?["title"] as? String ?? k).tag(k)
                    }
                }
                Button("Add") { selection("effect",["type":effect]) }
            }.helpSpotlight("motion-effects")
            HelpDisclosure("Link to audio", "motion-link") {
                VStack(alignment:.leading) {
                    Text("Right-click a numeric control to link it to the mix. Set the output range here first.")
                    HStack {
                        Text("Low"); TextField("Low",value:$low,format:.number)
                        Text("High"); TextField("High",value:$high,format:.number)
                    }
                    Stepper("Band \(band)", value:$band,in:0...47)
                }
            }
            ForEach(c.effectOrder,id:\.self) { id in
                if let fx = c.effects[id], let def = definitions[fx.type] {
                    effectRow(id,fx,def,c)
                }
            }
        }.padding(5)
    }
    private func effectRow(_ id:String,_ fx:EffectModel,_ def:[String:Any],_ clip:ClipModel)->some View {
        let specs = def["params"] as? [String:[String:Any]] ?? [:]
        let row = "motion-row:" + id
        return HelpDisclosure(def["title"] as? String ?? fx.type, row, reveals: ["motion-toggle:" + id] + specs.keys.map { row + ":" + $0 }) {
            VStack(alignment:.leading,spacing:7) {
                HStack {
                    Button(fx.enabled ? "Disable" : "Enable") { selection("effect",["type":fx.type,"effectId":id,"enabled":!fx.enabled]) }.helpSpotlight("motion-toggle:" + id)
                    Button("Remove") { selection("remove",["effectId":id]) }
                }
                ForEach(specs.keys.sorted().filter{!["maps","envelope"].contains($0)},id:\.self) { key in
                    if let spec = specs[key] {
                        MotionControl(key:key,spec:spec,value:fx.params[key],frame:store.localEffectTime(clip)) { v in
                            selection("effect",["effectId":id,"type":fx.type,"params":[key:v]])
                        }.helpSpotlight(row + ":" + key).contextMenu {
                            if spec["type"] as? String == "number" && fx.type != "motion.link" {
                                ForEach(["kick","snare","hat","beat","rms","band"],id:\.self) { channel in
                                    Button("Link to \(channel)") { selection("link",["target":id,"param":key,"source":channel,"band":band,"low":max(low, spec["min"] as? Double ?? low),"high":min(high, spec["max"] as? Double ?? high)]) }
                                }
                            }
                        }
                    }
                }
            }.padding(.vertical,6)
        }
    }
    private func vision(_ c:ClipModel)->some View {
        VStack(alignment:.leading,spacing:8) {
            Stepper("Sample every \(stride) frames",value:$stride,in:1...120).helpSpotlight("vision-sample")
            HStack {
                Button("Subject mask") { selection("segment",["stride":stride]) }
                Button("Depth") { selection("depth",["stride":stride]) }
                Button(c.source.kind == "text" ? "Avoid faces" : "Follow face") {
                    selection(c.source.kind == "text" ? "avoid" : "reframe",["stride":stride])
                }
            }.helpSpotlight("vision-tools")
            HelpDisclosure("Screen replacement", "vision-screen") {
                VStack(alignment:.leading) {
                    Text("Select the replacement layer, then choose the footage containing the screen.")
                    Picker("Footage",selection:$source) {
                        Text("Layers below").tag("")
                        ForEach((store.sequence?.clips.keys.map{$0} ?? []).sorted(),id:\.self){ k in
                            Text(store.sequence?.clips[k]?.name ?? k).tag(k)
                        }
                    }
                    Text("Corners clockwise from top left, 0 to 1")
                    TextField("Screen corners",text:$corners)
                    Button("Track screen") {
                        guard let q = try? JSONSerialization.jsonObject(with:Data(corners.utf8)) else { message = "Enter four [x,y] corners"; return }
                        var body:[String:Any] = ["stride":1,"points":q]
                        if !source.isEmpty {body["sourceClipId"] = source}
                        selection("track",body)
                    }
                }
            }
            Menu("Use imported matte or depth") {
                ForEach((store.project?.assets.keys.map{$0} ?? []).sorted(),id:\.self) { aid in
                    if let asset = store.project?.assets[aid], let st = asset.streams.first(where:{$0.value.kind != "audio"}) {
                        Menu(asset.name) {
                            Button("Luma matte"){selection("segment",["assetId":aid,"streamId":st.key])}
                            Button("Depth map"){selection("depth",["assetId":aid,"streamId":st.key])}
                        }
                    }
                }
            }.helpSpotlight("vision-map")
        }.padding(5)
    }
}

private struct MotionControl: View {
    let key:String
    let spec:[String:Any]
    let value:AnyCodable?
    let frame:Int64
    let apply:(Any)->Void
    @State private var draft = ""
    @State private var number = 0.0
    private var kind:String {spec["type"] as? String ?? ""}
    private var rows: [KeyframeEntry] { extractKeyframes(from: value) }
    private func sync(){
        if let text=value?.stringValue {draft=text}
        else if let value,let data=try? JSONEncoder().encode(value){draft=String(decoding:data,as:UTF8.self)}
        number = evaluateParamValue(value, at: frame, default: spec["default"] as? Double ?? 0)
    }
    private func save(_ animated: Bool) {
        if animated { apply(settingKeyframe(rows, at: frame, value: number)) }
        else { apply(number) }
    }
    var body:some View {
        HStack(spacing:5){
            Text(key).frame(width:68,alignment:.leading)
            if kind=="number",let min=spec["min"] as? Double,let max=spec["max"] as? Double {
                Slider(value:$number,in:min...max,onEditingChanged:{ if !$0 {save(!rows.isEmpty)} })
                TextField(key,value:$number,format:.number).frame(width:52).onSubmit{save(!rows.isEmpty)}
                Button{save(true)}label:{Image(systemName:rows.isEmpty ? "diamond":"diamond.fill")}.help("Set key at playhead")
            } else if let choices=spec["values"] as? [String] {
                Picker("",selection:Binding(get:{value?.stringValue ?? choices.first ?? ""},set:{apply($0)})){
                    ForEach(choices,id:\.self){Text($0)}
                }.labelsHidden()
            } else {
                TextField(key,text:$draft).onSubmit{
                    if ["points","cues"].contains(kind){
                        if let v=try? JSONSerialization.jsonObject(with:Data(draft.utf8)){apply(v)}
                    }else{apply(draft)}
                }
            }
        }.onAppear{sync()}.onChange(of:value){_,_ in sync()}.onChange(of:frame){_,_ in if !rows.isEmpty {sync()}}
    }
}
