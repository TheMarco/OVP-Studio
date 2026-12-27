import SwiftUI
import UniformTypeIdentifiers
import AppKit

/// Shader Studio: browsable GLSL/WGSL effect packages inside Motion.
/// All backend work goes through `store.motionRequest` JSON actions.
struct ShaderPlugin: Identifiable {
    let id: String
    let builtin: Bool
    let manifest: [String: Any]
    let source: String
    var hash: String { id }
    var name: String { (manifest["name"] as? String) ?? id }
    var type: String { (manifest["type"] as? String) ?? "effect" }
    var controls: [String: [String: Any]] { manifest["controls"] as? [String: [String: Any]] ?? [:] }
    var presets: [String: [String: Any]] { manifest["presets"] as? [String: [String: Any]] ?? [:] }
    static func from(_ d: [String: Any]) -> ShaderPlugin? {
        guard let hash = d["hash"] as? String else { return nil }
        return ShaderPlugin(id: hash, builtin: (d["builtin"] as? Bool) ?? false,
            manifest: d["manifest"] as? [String: Any] ?? [:], source: d["source"] as? String ?? "")
    }
}

struct ShaderPackage {
    static func make(manifest: [String: Any], source: String) -> [String: Any] {
        ["manifest": manifest, "source": source]
    }
    static func parseManifest(_ text: String) -> (manifest: [String: Any]?, error: String?) {
        guard let data = text.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return (nil, "Manifest is not valid JSON.")
        }
        return (obj, nil)
    }
}

private func shaderColor(_ s: String) -> Color {
    var h = s.trimmingCharacters(in: .whitespaces).replacingOccurrences(of: "#", with: "")
    if h.count == 6 { h += "FF" }
    guard h.count == 8, let v = UInt64(h, radix: 16) else { return .white }
    return Color(red: Double((v >> 24) & 0xff) / 255, green: Double((v >> 16) & 0xff) / 255,
        blue: Double((v >> 8) & 0xff) / 255, opacity: Double(v & 0xff) / 255)
}

private func shaderImage(_ base64: String) -> NSImage? {
    guard let data = Data(base64Encoded: base64) else { return nil }
    return NSImage(data: data)
}

struct ShaderStudioSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Bindable var store: StudioStore
    @State private var editorPreview: NSImage?
    @State private var previewVersion = 0
    @State private var plugins: [ShaderPlugin] = []
    @State private var pending: [ShaderPlugin] = []
    @State private var selectedHash: String?
    @State private var preferredEffect: String?
    @State private var search = ""
    @State private var category = "All"
    @State private var favsOnly = false
    @State private var favorites: Set<String> = Set(UserDefaults.standard.stringArray(forKey: "ovp.shader.favs") ?? [])
    @State private var params: [String: Any] = [:]
    @State private var mix = 1.0
    @State private var before = false
    @State private var preview: NSImage?
    @State private var loadThumbnails = false
    @State private var busy = false
    @State private var message = ""
    @State private var showEditor = false
    @State private var showImport = false
    @State private var confirmInstall = false
    @State private var enableNewLayer = false
    @State private var auxClip = ""
    @State private var newStart: Int64 = 0
    @State private var newLength = 96
    @State private var enabledFlag = true
    @State private var previewTask: Task<Void, Never>?
    @State private var editorManifest = ""
    @State private var editorSource = ""
    @State private var editorDiag = ""
    @State private var importPath = ""

    private var videoClipId: String? {
        guard let clip = store.selectedClip, store.sequence?.tracks[clip.trackId]?.kind == "video" else { return nil }
        return store.selectedClipId
    }
    private var selected: ShaderPlugin? { plugins.first(where: { $0.id == selectedHash }) }
    private var categories: [String] { ["All", "effect", "generator", "overlay", "visualizer", "transition"] }
    private var filtered: [ShaderPlugin] {
        plugins.filter { p in
            (!favsOnly || favorites.contains(p.id))
                && (category == "All" || p.type == category)
                && (search.isEmpty || p.name.localizedCaseInsensitiveContains(search))
        }
    }
    private var clipShaderEffects: [(id: String, fx: EffectModel)] {
        guard let c = store.selectedClip else { return [] }
        return c.effectOrder.compactMap { id in
            guard let fx = c.effects[id], fx.type == "shader.plugin" else { return nil }
            return (id, fx)
        }
    }
    private var missingEffects: [(id: String, fx: EffectModel)] {
        let known = Set(plugins.map(\.id))
        return clipShaderEffects.filter { _, fx in
            let h = effectHash(fx)
            return !h.isEmpty && !known.contains(h)
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            header
            if busy { ProgressView("Working…").controlSize(.small) }
            if !message.isEmpty { Text(message).foregroundStyle(.secondary).textSelection(.enabled) }
            HSplitView {
                browserPane.frame(minWidth: 260)
                detailPane.frame(minWidth: 300)
            }
            if let c = store.selectedClip { missingRow(clip: c) }
            pendingPane
        }
        .controlSize(.small).font(.system(size: 11)).padding(12)
        .frame(minWidth: 760, minHeight: 520)
        .background(Color(nsColor: .windowBackgroundColor))
        .onAppear { refresh() }
        .onChange(of: selectedHash) { _, _ in selectEffect(nil) }
        .onChange(of: videoClipId) { _, _ in selectEffect(nil) }
        .onChange(of: auxClip) { _, _ in queuePreview() }
        .onChange(of: enableNewLayer) { _, _ in queuePreview() }
        .onDisappear { previewTask?.cancel() }
        .sheet(isPresented: $showEditor) { editorSheet }
        .sheet(isPresented: $showImport) { importSheet }

    }

    // MARK: - Panes (kept small for inference)
    private var header: some View {
        HStack {
            Text("Shader Studio").font(.headline)
            Spacer()
            TextField("Search", text: $search).frame(width: 130)
            Picker("Type", selection: $category) {
                ForEach(categories, id: \.self) { Text($0) }
            }.frame(width: 120)
            Toggle("Favorites", isOn: $favsOnly).toggleStyle(.checkbox)
            Button("Refresh") { refresh() }
            Button("New…") { openEditor(nil) }
            Button("Import…") { showImport = true }
            Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
        }
    }

    private var browserPane: some View {
        List(filtered) { p in
            ShaderRow(store: store, plugin: p, fav: favorites.contains(p.id), loadThumbnails: loadThumbnails,
                toggleFav: { toggleFav(p) }, select: { selectedHash = p.id })
            .listRowBackground(p.id == selectedHash ? Color.accentColor.opacity(0.2) : Color.clear)
        }
    }

    private var detailPane: some View {
        ScrollView {
            if let p = selected {
                VStack(alignment: .leading, spacing: 8) {
                    detailHeader(p)
                    if !enableNewLayer { effectPicker(p) }
                    previewView(p)
                    presetRow(p)
                    mixRow
                    controlsList(p)
                    applyRow(p)
                }.padding(6)
            } else {
                Text("Pick a shader to preview and apply.").foregroundStyle(.secondary).padding()
            }
        }
    }

    private func detailHeader(_ p: ShaderPlugin) -> some View {
        HStack {
            Text(p.name).font(.headline)
            Text(p.type).foregroundStyle(.secondary)
            if p.builtin { Text("built-in").foregroundStyle(.secondary) }
            Spacer()
            Button(favorites.contains(p.id) ? "Unfavorite" : "Favorite") { toggleFav(p) }
        }
    }

    private func previewView(_ p: ShaderPlugin) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            if let img = preview {
                Image(nsImage: img).resizable().aspectRatio(16 / 9, contentMode: .fit)
                    .cornerRadius(6).frame(maxWidth: 480)
            } else {
                RoundedRectangle(cornerRadius: 6).fill(Color.white.opacity(0.06))
                    .aspectRatio(16 / 9, contentMode: .fit).frame(maxWidth: 480)
                    .overlay(Text("Preview").foregroundStyle(.secondary))
            }
            if enableNewLayer || videoClipId == nil {
                Text("Demo scene · sample audio levels").foregroundStyle(.secondary)
            }
            Toggle("Show original (before)", isOn: $before).onChange(of: before) { _, _ in queuePreview() }
            Text("320×180 live preview. Hover a row to animate it.").foregroundStyle(.secondary)
        }
    }

    private func presetRow(_ p: ShaderPlugin) -> some View {
        Group {
            if !p.presets.isEmpty {
                Menu("Presets") {
                    ForEach(p.presets.keys.sorted(), id: \.self) { name in
                        Button(name) { applyPreset(p, name: name) }
                    }
                }
            }
        }
    }

    private var mixRow: some View {
        HStack {
            Text("Mix")
            Slider(value: $mix, in: 0 ... 1).onChange(of: mix) { _, _ in queuePreview() }
            Text(String(format: "%.2f", mix)).frame(width: 36)
        }
    }

    private func controlsList(_ p: ShaderPlugin) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(p.controls.keys.sorted(), id: \.self) { key in
                ShaderControlRow(key: key, spec: p.controls[key] ?? [:],
                    frame: localFrame, value: params[key]) { params[key] = $0; queuePreview() }
            }
        }
    }

    private func applyRow(_ p: ShaderPlugin) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            if !["effect", "transition"].contains(p.type) {
                Toggle("New layer at playhead", isOn: $enableNewLayer)
            }
            if enableNewLayer {
                HStack {
                    TextField("Start", value: $newStart, format: .number).frame(width: 70)
                    TextField("Length", value: $newLength, format: .number).frame(width: 60)
                }
            } else {
                Text(videoClipId == nil ? "Select a video clip to apply this look. Showing a demo." : (store.selectedClip?.name ?? ""))
                    .foregroundStyle(.secondary)
            }
            HStack {
                if !enableNewLayer, let upd = updateTarget(p) {
                    Button("Update") { applyShader(p, update: upd) }
                        .disabled(p.type == "transition" && auxClip.isEmpty)
                    Button(enabledFlag ? "Disable" : "Enable") { toggleEffect(p, effectId: upd) }
                    Button("Remove") { removeEffect(effectId: upd) }
                } else {
                    Button(enableNewLayer ? "Add layer" : "Apply to clip") { applyShader(p, update: nil) }
                        .disabled((!enableNewLayer && videoClipId == nil) || (p.type == "transition" && auxClip.isEmpty))
                }
                Button("Edit…") { openEditor(p) }
                Button("Export…") { exportPackage(p) }
            }
            if p.type == "transition" {
                Picker("Second clip", selection: $auxClip) {
                    Text("Choose another video clip").tag("")
                    ForEach((store.sequence?.clips.keys.map { $0 } ?? []).sorted(), id: \.self) { key in
                        if key != videoClipId, let c = store.sequence?.clips[key], store.sequence?.tracks[c.trackId]?.kind == "video" {
                            Text("\(c.name) · \(c.start)").tag(key)
                        }
                    }
                }
            }
        }
    }

    private func missingRow(clip: ClipModel) -> some View {
        Group {
            if !missingEffects.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(missingEffects, id: \.id) { item in
                        HStack {
                            Text("Missing shader “\(effectHash(item.fx))” on this clip.").foregroundStyle(.orange)
                            Button("Remove") { removeEffect(effectId: item.id) }
                        }
                    }
                }
            }
        }
    }

    private var pendingPane: some View {
        Group {
            if !pending.isEmpty {
                GroupBox("Agent review — pending installs") {
                    ScrollView {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(pending) { p in
                            HStack {
                                Text(p.name)
                                Text(p.type).foregroundStyle(.secondary)
                                Spacer()
                                Button("Review") { openEditor(p); editorDiag = "Pending hash \(p.id). Review, then Install." }
                                Button("Reject") { reject(hash: p.id) }
                            }
                        }
                        Text("Installs need your explicit approval and are never automatic.")
                            .foregroundStyle(.secondary)
                    }.padding(4)
                    }.frame(maxHeight: 126)
                }
            }
        }
    }

    private var localFrame: Int64 {
        guard !enableNewLayer, videoClipId != nil, let c = store.selectedClip else { return 0 }
        return store.localEffectTime(c)
    }

    // MARK: - Store plumbing
    private func run(_ body: [String: Any], done: (([String: Any]) -> Void)? = nil) {
        busy = true
        message = ""
        store.motionRequest(body) { report in
            busy = false
            if let error = report["error"] as? String {
                message = error
                if showEditor { editorDiag = error }
                return
            }
            done?(report)
        }
    }

    private func refresh(backupName: String? = nil) {
        run(["action": "shader_list"]) { report in
            let list = report["plugins"] as? [[String: Any]] ?? []
            plugins = list.compactMap(ShaderPlugin.from)
            pending = (report["pending"] as? [[String: Any]] ?? []).compactMap(ShaderPlugin.from)
            if selected == nil {
                let attached = clipShaderEffects.map { effectHash($0.fx) }
                selectedHash = plugins.first { attached.contains($0.id) }?.id ?? plugins.first?.id
            } else { resetParams(); queuePreview() }
            var notices = report["warnings"] as? [String] ?? []
            if let name = backupName {
                notices.insert("Shader restored. The previous file is saved as \(name) in your shader library.", at: 0)
            }
            message = notices.joined(separator: "\n")
        }
    }

    private func resetParams() {
        guard let p = selected else { params = [:]; return }
        preferredEffect = updateTarget(p)
        newStart = Int64(store.currentFrame)
        enableNewLayer = updateTarget(p) == nil && (p.type == "generator" || p.type == "visualizer" || (p.type == "overlay" && videoClipId == nil))
        enabledFlag = true
        auxClip = ""
        var next: [String: Any] = [:]
        if let upd = updateTarget(p), let fx = store.selectedClip?.effects[upd] {
            enabledFlag = fx.enabled
            auxClip = fx.params["ovpAux"]?.stringValue ?? ""
            for (k, v) in anyParams(fx) where p.controls[k] != nil { next[k] = v }
        }
        for (k, spec) in p.controls where next[k] == nil {
            if let d = spec["default"] { next[k] = d }
        }
        params = next
        mix = currentMix() ?? 1.0
    }

    private func queuePreview() {
        previewTask?.cancel()
        previewVersion += 1
        let version = previewVersion
        guard let p = selected else { return }
        let prm = params
        let fr = enableNewLayer || videoClipId == nil ? 24 : Int(store.currentFrame)
        let bef = before
        let cid: String? = enableNewLayer ? nil : videoClipId
        previewTask = Task {
            try? await Task.sleep(nanoseconds: 350_000_000)
            guard !Task.isCancelled else { return }
            var body: [String: Any] = ["action": "shader_preview", "hash": p.id, "params": prm, "frame": fr, "before": bef]
            body["mix"] = mix
            if let cid {
                body["clipId"] = cid
                if let eid = updateTarget(p) { body["effectId"] = eid }
                if !auxClip.isEmpty { body["auxClipId"] = auxClip }
            }
            store.motionRequest(body) { report in
                guard version == previewVersion else { return }
                if let b64 = report["png"] as? String { preview = shaderImage(b64) }
                if let error = report["error"] as? String { preview = nil; message = error }
            }
            // The engine processes requests serially. Submit the selected
            // frame before the first batch of gallery thumbnails.
            loadThumbnails = true
        }
    }

    private func applyPreset(_ p: ShaderPlugin, name: String) {
        if let preset = p.presets[name] {
            for (k, v) in preset where p.controls[k] != nil { params[k] = v }
            queuePreview()
        }
    }

    private func toggleFav(_ p: ShaderPlugin) {
        if favorites.contains(p.id) { favorites.remove(p.id) } else { favorites.insert(p.id) }
        UserDefaults.standard.set(Array(favorites), forKey: "ovp.shader.favs")
    }

    private func effectHash(_ fx: EffectModel) -> String { fx.packageHash ?? "" }

    private func anyParams(_ fx: EffectModel) -> [String: Any] {
        guard let data = try? JSONEncoder().encode(fx.params),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return [:] }
        return obj
    }

    private func currentMix() -> Double? {
        guard let upd = selected.flatMap({ updateTarget($0) }),
              let fx = store.selectedClip?.effects[upd],
              let data = try? JSONEncoder().encode(fx.params),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return nil }
        return (obj["ovpMix"] as? Double) ?? ((obj["ovpMix"] as? NSNumber)?.doubleValue)
    }

    private func copies(of plugin: ShaderPlugin) -> [(id: String, fx: EffectModel)] {
        clipShaderEffects.filter { effectHash($0.fx) == plugin.id }
    }

    private func updateTarget(_ p: ShaderPlugin) -> String? {
        let matches = copies(of: p)
        return matches.first { $0.id == preferredEffect }?.id ?? matches.first?.id
    }

    private func selectEffect(_ id: String?) {
        preferredEffect = id
        preview = nil
        before = false
        resetParams()
        queuePreview()
    }

    @ViewBuilder
    private func effectPicker(_ plugin: ShaderPlugin) -> some View {
        let matches = copies(of: plugin)
        if matches.count > 1 {
            Picker("Effect copy", selection: Binding(
                get: { updateTarget(plugin) ?? "" },
                set: { selectEffect($0) }
            )) {
                ForEach(Array(matches.enumerated()), id: \.element.id) { index, item in
                    Text("\(index + 1) · \(item.fx.enabled ? "Enabled" : "Disabled") · \(item.id)")
                        .tag(item.id)
                }
            }
        }
    }

    private func applyShader(_ p: ShaderPlugin, update: String?) {
        var body: [String: Any] = ["action": "shader_apply", "hash": p.id, "params": params, "mix": mix]
        if enableNewLayer {
            body["start"] = Int(newStart); body["length"] = newLength
        } else if let cid = videoClipId {
            body["clipId"] = cid
        }
        if let update { body["effectId"] = update }
        if !enableNewLayer && !auxClip.isEmpty { body["auxClipId"] = auxClip }
        if let upd = update, let fx = store.selectedClip?.effects[upd] { body["enabled"] = fx.enabled }
        run(body) { _ in refresh() }
    }

    private func toggleEffect(_ p: ShaderPlugin, effectId: String) {
        guard let fx = store.selectedClip?.effects[effectId],
              let cid = videoClipId else { return }
        run(["action": "shader_apply", "hash": p.id, "clipId": cid, "effectId": effectId, "enabled": !fx.enabled]) { _ in
            enabledFlag = !fx.enabled
        }
    }

    private func removeEffect(effectId: String) {
        guard let cid = videoClipId else { return }
        run(["action": "shader_remove", "clipId": cid, "effectId": effectId]) { _ in
            selectEffect(effectId == preferredEffect ? nil : preferredEffect)
        }
    }

    private func reject(hash: String) {
        run(["action": "shader_reject", "hash": hash]) { _ in refresh() }
    }

    private func openEditor(_ p: ShaderPlugin?) {
        if let p, let data = try? JSONSerialization.data(withJSONObject: p.manifest, options: [.prettyPrinted, .sortedKeys]) {
            editorManifest = String(data: data, encoding: .utf8) ?? ""
        } else {
            editorManifest = """
                {"name":"My effect","version":"0.1.0","type":"effect","language":"glsl",
                "controls":{"uStrength":{"type":"slider","label":"Strength","min":0,"max":1,"step":0.01,"default":0.5}},
                "presets":{"Soft":{"uStrength":0.3}}}
                """
        }
        editorSource = p?.source ?? "vec4 effect(vec2 uv){ vec4 c = source(uv); return vec4(mix(c.rgb, c.bgr, uStrength), c.a); }"
        editorDiag = ""
        editorPreview = nil
        showEditor = true
    }

    private func editorPackage() -> [String: Any]? {
        let (manifest, error) = ShaderPackage.parseManifest(editorManifest)
        if let error { editorDiag = error; return nil }
        guard let manifest else { editorDiag = "Manifest is not valid JSON."; return nil }
        return ShaderPackage.make(manifest: manifest, source: editorSource)
    }

    private func validateEditor() {
        guard let pkg = editorPackage() else { return }
        run(["action": "shader_validate", "package": pkg]) { report in
            editorDiag = (report["hash"] as? String).map { "Valid. Hash \($0)." } ?? "No hash returned."
        }
    }

    private func previewEditor() {
        guard let pkg = editorPackage() else { return }
        editorPreview = nil
        run(["action": "shader_preview", "package": pkg, "frame": 24]) { report in
            editorDiag = ""
            if let b64 = report["png"] as? String { editorPreview = shaderImage(b64) }
        }
    }

    private func install() {
        guard let pkg = editorPackage() else { return }
        run(["action": "shader_install", "package": pkg]) { report in
            selectedHash = report["hash"] as? String
            showEditor = false
            refresh(backupName: report["backupName"] as? String)
        }
    }

    private func exportPackage(_ p: ShaderPlugin) {
        let panel = NSSavePanel()
        panel.allowedContentTypes = [UTType(filenameExtension: "ovpshader") ?? .data]
        panel.nameFieldStringValue = "\(p.name).ovpshader"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        run(["action": "shader_export",
             "package": ShaderPackage.make(manifest: p.manifest, source: p.source), "path": url.path])
    }

    private func importFromPath() {
        guard !importPath.isEmpty else { message = "Enter a .ovpshader path or folder."; return }
        run(["action": "shader_import", "path": importPath]) { report in
            if let pkg = report["package"] as? [String: Any] {
                editorManifest = pretty(pkg["manifest"])
                editorSource = pkg["source"] as? String ?? ""
                editorDiag = "Imported \((report["hash"] as? String) ?? ""). Review, then Install."
                editorPreview = nil
                showImport = false
                showEditor = true
            }
        }
    }

    private func pretty(_ v: Any?) -> String {
        guard let v, let data = try? JSONSerialization.data(withJSONObject: v, options: [.prettyPrinted, .sortedKeys]),
              let s = String(data: data, encoding: .utf8) else { return "" }
        return s
    }

    private var editorSheet: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Shader package editor").font(.headline)
            Text("Manifest JSON plus GLSL/WGSL source. Validate first, then install.").foregroundStyle(.secondary)
            Text("Manifest").foregroundStyle(.secondary)
            TextEditor(text: $editorManifest).font(.system(size: 11, design: .monospaced)).frame(minHeight: 130)
                .border(Color.white.opacity(0.12))
            Text("Source").foregroundStyle(.secondary)
            TextEditor(text: $editorSource).font(.system(size: 11, design: .monospaced)).frame(minHeight: 130)
                .border(Color.white.opacity(0.12))
            if let editorPreview { Image(nsImage: editorPreview).resizable().frame(width: 224, height: 126) }
            if !editorDiag.isEmpty { Text(editorDiag).foregroundStyle(.secondary).textSelection(.enabled) }
            HStack {
                Button("Validate") { validateEditor() }
                Button("Preview") { previewEditor() }
                Button("Install…") { confirmInstall = true }
                Spacer()
                Button("Close") { showEditor = false }
            }
        }.controlSize(.small).font(.system(size: 11)).padding(14).frame(minWidth: 560, minHeight: 480)
        .alert("Install shader?", isPresented: $confirmInstall) {
            Button("Install") { install() }
            Button("Cancel", role: .cancel) {}
        } message: { Text("Only install packages you trust and have reviewed.") }
    }

    private var importSheet: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Import shader package").font(.headline)
            Text("Pick a .ovpshader JSON file or a folder with manifest.json + shader.glsl/wgsl. You can review the source before installing.")
                .foregroundStyle(.secondary)
            HStack {
                TextField("Path", text: $importPath).frame(minWidth: 320)
                Button("Choose…") {
                    let panel = NSOpenPanel()
                    panel.canChooseFiles = true
                    panel.canChooseDirectories = true
                    if panel.runModal() == .OK { importPath = panel.url?.path ?? "" }
                }
            }
            HStack {
                if !message.isEmpty { Text(message).foregroundStyle(.orange) }
                Button("Import for review") { importFromPath() }
                Spacer()
                Button("Close") { showImport = false }
            }
        }.controlSize(.small).font(.system(size: 11)).padding(14).frame(minWidth: 480)
            .onDrop(of: [.fileURL], isTargeted: nil) { providers in
                for item in providers {
                    _ = item.loadObject(ofClass: URL.self) { url, _ in
                        if let url { DispatchQueue.main.async { self.importPath = url.path } }
                    }
                }
                return true
            }
    }
}

private struct ShaderRow: View {
    @Bindable var store: StudioStore
    let plugin: ShaderPlugin
    let fav: Bool
    let loadThumbnails: Bool
    let toggleFav: () -> Void
    let select: () -> Void
    @State private var thumb: NSImage?
    @State private var hover = false
    @State private var busy = false
    var body: some View {
        HStack(spacing: 8) {
            thumbView
            VStack(alignment: .leading, spacing: 2) {
                Text(plugin.name).lineLimit(1)
                Text(plugin.type).foregroundStyle(.secondary)
            }
            Spacer()
            Button(fav ? "★" : "☆", action: toggleFav).buttonStyle(.plain)
        }
        .contentShape(Rectangle())
        .onTapGesture(perform: select)
        .task(id: loadThumbnails) {
            if loadThumbnails && thumb == nil { loadThumb(frame: 0) }
        }
        .onHover { hovering in
            hover = hovering
            if hovering { animateThumb() }
        }
    }
    private var thumbView: some View {
        Group {
            if let thumb { Image(nsImage: thumb).resizable().frame(width: 96, height: 54).cornerRadius(4) }
            else { RoundedRectangle(cornerRadius: 4).fill(Color.white.opacity(0.08)).frame(width: 96, height: 54) }
        }
    }
    private func loadThumb(frame: Int) {
        guard !busy else { return }
        busy = true
        store.motionRequest(["action": "shader_preview",
            "hash": plugin.id,
            "frame": frame, "before": false]) { report in
            busy = false
            if let b64 = report["png"] as? String { thumb = shaderImage(b64) }
        }
    }
    private func animateThumb() {
        Task {
            for frame in stride(from: 0, to: 48, by: 12) {
                if !hover { break }
                await MainActor.run { loadThumb(frame: frame) }
                try? await Task.sleep(nanoseconds: 400_000_000)
            }
        }
    }
}

private struct ShaderControlRow: View {
    let key: String
    let spec: [String: Any]
    let frame: Int64
    let value: Any?
    let apply: (Any) -> Void
    @State private var number = 0.0
    @State private var text = ""
    @State private var flag = false
    @State private var choice = ""
    private var kind: String { spec["type"] as? String ?? "" }
    private var label: String { (spec["label"] as? String) ?? key }
    var body: some View {
        Group {
            if kind == "slider" { sliderRow }
            else if kind == "toggle" { toggleRow }
            else if kind == "color" { colorRow }
            else if kind == "choice" { choiceRow }
            else { unknownRow }
        }
        .onAppear(perform: sync)
        .onChange(of: frame) { _, _ in sync() }
        .onChange(of: String(describing: value)) { _, _ in sync() }
    }
    private var sliderRow: some View {
        let lo = (spec["min"] as? Double) ?? 0
        let hi = (spec["max"] as? Double) ?? 1
        return HStack {
            Text(label).frame(width: 90, alignment: .leading)
            Slider(value: $number, in: lo ... hi, onEditingChanged: { if !$0 { setNumber() } })
            TextField(label, value: $number, format: .number).frame(width: 56)
                .onSubmit { setNumber() }
            keyButton
        }
    }
    private var toggleRow: some View {
        HStack {
            Text(label).frame(width: 90, alignment: .leading)
            Toggle("", isOn: $flag).labelsHidden().onChange(of: flag) { _, v in apply(v) }
        }
    }
    private var colorRow: some View {
        HStack {
            Text(label).frame(width: 90, alignment: .leading)
            ColorPicker("", selection: Binding(
                get: { shaderColor(text) },
                set: { c in
                    if let comps = NSColor(c).usingColorSpace(.sRGB) {
                        let r = Int(comps.redComponent * 255), g = Int(comps.greenComponent * 255)
                        let b = Int(comps.blueComponent * 255), a = Int(comps.alphaComponent * 255)
                        let s = String(format: "#%02X%02X%02X%02X", r, g, b, a)
                        text = s; apply(s)
                    }
                })).labelsHidden().frame(width: 30)
            TextField("#RRGGBB[AA]", text: $text).frame(width: 110).onSubmit { apply(text) }
        }
    }
    private var choiceRow: some View {
        let values = (spec["values"] as? [String]) ?? []
        return HStack {
            Text(label).frame(width: 90, alignment: .leading)
            Picker("", selection: $choice) {
                ForEach(values, id: \.self) { Text($0) }
            }.labelsHidden().onChange(of: choice) { _, v in apply(v) }
        }
    }
    private var unknownRow: some View {
        HStack {
            Text(label).frame(width: 90, alignment: .leading)
            TextField(key, text: $text).onSubmit { apply(text) }
        }
    }
    private func setNumber(key: Bool = false) {
        if !key && keyList().isEmpty { apply(number); return }
        apply(settingKeyframe(keyList(), at: frame, value: number))
    }
    private var keyButton: some View {
        Button { setNumber(key: true) } label: { Image(systemName: keyList().isEmpty ? "diamond" : "diamond.fill") }
        .help("Keyframe at playhead (clip-local frame)")
    }
    private func sync() {
        if kind == "slider" {
            number = (value as? Double) ?? sampleKeyframes(keyList(), at: frame)
                ?? (spec["default"] as? Double) ?? 0
        } else if kind == "toggle" {
            flag = (value as? Bool) ?? ((spec["default"] as? Bool) ?? false)
        } else if kind == "color" {
            text = (value as? String) ?? ((spec["default"] as? String) ?? "#FFFFFFFF")
        } else if kind == "choice" {
            let values = (spec["values"] as? [String]) ?? []
            choice = (value as? String) ?? ((spec["default"] as? String) ?? values.first ?? "")
        } else {
            text = (value as? String) ?? ""
        }
    }
    private func keyList() -> [KeyframeEntry] {
        guard let dict = value as? [String: Any], let keys = dict["keys"] as? [[String: Any]] else { return [] }
        return keys.compactMap { item in
            guard let at = item["at"] as? Int64, let value = item["value"] as? Double else { return nil }
            return KeyframeEntry(at: at, value: value, toNext: item["toNext"] as? String ?? "linear")
        }
    }
}
