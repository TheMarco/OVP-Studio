import SwiftUI

private struct Routing: Decodable {
  struct Node: Decodable {
    var output: String?
    var layout: String?
    var gainDb: Double?
    var matrix: [[Double]]?
  }
  var tracks: [String: Node]?
  var buses: [String: Node]?
  var master: Node?
}

struct BusMixer: View {
  @Bindable var store: StudioStore
  @State private var name = ""
  private var routing: Routing {
    guard let raw = store.sequence?.extensions?["ovp.routing"],
      let data = try? JSONEncoder().encode(raw),
      let result = try? JSONDecoder().decode(Routing.self, from: data)
    else { return Routing() }
    return result
  }
  private func add(_ bus: String) {
    store.editAction("routeAudio", ["busId": bus]) { _ in name = "" }
  }
  var body: some View {
    let graph = routing
    let buses = (graph.buses ?? [:]).keys.sorted()
    let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
    HelpDisclosure("Buses and outputs", "buses") {
      Text("Route tracks through buses. Meter reads peaks over the next second.")
      HStack {
        TextField("Bus name", text: $name)
        Button("Add bus") { add(trimmed) }.disabled(
          trimmed.isEmpty || trimmed == "master" || buses.contains(trimmed))
      }
      HStack {
        ForEach(["dialogue", "music", "effects"].filter { !buses.contains($0) }, id: \.self) {
          bus in
          Button("+ " + bus) { add(bus) }
        }
      }
      if let seq = store.sequence {
        ForEach(seq.trackOrder, id: \.self) { id in
          if let track = seq.tracks[id], track.kind == "audio" {
            RouteRow(
              store: store, id: id, trackName: track.name, node: graph.tracks?[id] ?? .init(),
              buses: buses)
          }
        }
      }
      ForEach(buses + ["master"], id: \.self) { id in
        let node = id == "master" ? graph.master : graph.buses?[id]
        RouteRow(store: store, id: id, trackName: nil, node: node ?? .init(), buses: buses)
      }
      Text(
        "Stems stop before the parent bus. Music and effects includes the music and effects buses through master."
      )
      Button("Music and effects WAV…") { store.printOutput("musicEffects") }
    }
  }
}

private struct RouteRow: View {
  @Bindable var store: StudioStore
  let id: String
  let trackName: String?
  let node: Routing.Node
  let buses: [String]
  @State private var meter = ""
  private let mappings: [(String, [[Double]])] = [
    ("Stereo", [[1, 0], [0, 1]]), ("Swap", [[0, 1], [1, 0]]), ("Left to both", [[1, 0], [1, 0]]),
    ("Right to both", [[0, 1], [0, 1]]),
  ]
  private var target: [String: Any] { [(trackName == nil ? "busId" : "trackId"): id] }
  private func set(_ key: String, _ value: Any) {
    var fields = target
    fields[key] = value
    store.editAction("routeAudio", fields)
  }
  private func measure() {
    store.editAction("audioMeter", target) { r in
      if let left = r["left"] as? NSNumber, let right = r["right"] as? NSNumber {
        meter = String(format: "%.1f / %.1f dBFS", left.doubleValue, right.doubleValue)
      }
    }
  }
  var body: some View {
    let master = id == "master" && trackName == nil
    let options = ["master"] + buses.filter { trackName != nil || $0 != id }
    let mapping = mappings.first(where: { $0.1 == (node.matrix ?? mappings[0].1) })?.0 ?? "Custom"
    VStack(alignment: .leading) {
      Divider()
      HStack {
        Text(trackName ?? id).bold()
        Spacer()
        Text(meter).monospacedDigit()
        Button("Meter") { measure() }
      }
      HStack {
        if !master {
          Picker(
            "Output",
            selection: Binding(get: { node.output ?? "master" }, set: { set("output", $0) })
          ) {
            ForEach(options, id: \.self) { Text($0).tag($0) }
          }
        }
        Menu(mapping) {
          ForEach(mappings.indices, id: \.self) { i in
            Button(mappings[i].0) { set("matrix", mappings[i].1) }
          }
        }
      }
      if trackName == nil {
        HStack {
          let gain = node.gainDb ?? 0
          Stepper(
            String(format: "%+.1f dB", gain),
            value: Binding(get: { gain }, set: { set("gainDb", $0) }), in: -96...24, step: 0.5)
          Toggle(
            "Mono",
            isOn: Binding(
              get: { node.layout == "mono" }, set: { set("layout", $0 ? "mono" : "stereo") }))
        }
        if !master {
          HStack {
            Button("Stem WAV…") { store.printOutput("bus", id: id) }
            Button("Remove bus") { set("remove", true) }.help("Return inputs to master")
          }
        }
      }
    }.onChange(of: store.project?.revision) { _, _ in meter = "" }
  }
}
