import AVFoundation
import SwiftUI

struct VoiceoverTake: Identifiable {
  let url: URL
  let directory: String
  let branch: String
  let start: Int64
  let revision: Int64
  var id: URL { url }

  enum End { case leavePanel, stopAndPlace, cancel }
  enum Placement { case ready, placing, placed }
  var placement: Placement = .ready
  var importedAsset: String?

  @MainActor func finish(_ reason: End, in store: StudioStore) {
    if reason == .cancel {
      do { try FileManager.default.removeItem(at: url) }
      catch { store.errorMessage = error.localizedDescription }
      return
    }
    store.keepVoiceover(self, place: reason == .stopAndPlace)
  }

  @MainActor func belongs(to store: StudioStore) -> Bool {
    directory == store.projectDir && branch == store.activeBranch
  }
}

/// Microphone voiceover recorder. Counts in, meters the input, writes one
/// PCM WAV per take, then hands the finished take to the project store.
/// The store owns placement so it can finish while this panel is closed.
struct VoiceoverPanel: View {
  @Bindable var store: StudioStore

  private enum Phase {
    case idle, permission
    case countIn(Int)
    case recording
  }

  @State private var generation = 0
  @State private var phase: Phase = .idle
  @State private var recorder: AVAudioRecorder?
  @State private var level: Double = 0
  @State private var message = ""
  private var takes: [VoiceoverTake] { store.voiceoverTakes.filter { $0.belongs(to: store) } }
  @State private var tick: Timer?
  @State private var meter: Timer?
  @State private var takeStart: Int64 = 0
  @State private var takeDir = ""
  @State private var takeBranch = ""
  @State private var takeRevision: Int64 = 0
  @State private var takeURL: URL?
  @State private var elapsed: TimeInterval = 0

  private static let maxSeconds: TimeInterval = 600

  private func takeFolder() -> URL? {
    if !takeDir.isEmpty {
      let folder = URL(fileURLWithPath: takeDir, isDirectory: true)
        .appendingPathComponent("Voiceover", isDirectory: true)
      try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
      return folder
    }
    return FileManager.default.temporaryDirectory
  }

  private func stopTimers() {
    tick?.invalidate()
    tick = nil
    meter?.invalidate()
    meter = nil
  }

  private func begin() {
    message = ""
    takeStart = store.currentFrame
    takeDir = store.projectDir
    takeBranch = store.activeBranch
    takeRevision = store.project?.revision ?? 0
    phase = .permission
    generation += 1
    let token = generation
    Task { @MainActor in
      let granted = await AVCaptureDevice.requestAccess(for: .audio)
      guard token == generation else { return }
      guard granted else {
        phase = .idle
        message = "Microphone access was denied. Allow it in System Settings, then try again."
        return
      }
      var count = 3
      phase = .countIn(count)
      tick = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { _ in
        guard generation == token else { return }
        count -= 1
        if count <= 0 { startRecording() } else { phase = .countIn(count) }
      }
    }
  }

  private func startRecording() {
    tick?.invalidate()
    tick = nil
    guard let folder = takeFolder() else {
      phase = .idle
      message = "Could not reach the voiceover folder."
      return
    }
    let url = folder.appendingPathComponent("voiceover-\(UUID().uuidString).wav")
    let settings: [String: Any] = [
      AVFormatIDKey: kAudioFormatLinearPCM,
      AVSampleRateKey: 48000.0,
      AVNumberOfChannelsKey: 1,
      AVLinearPCMBitDepthKey: 16,
      AVLinearPCMIsFloatKey: false,
      AVLinearPCMIsBigEndianKey: false,
    ]
    do {
      let recorder = try AVAudioRecorder(url: url, settings: settings)
      recorder.isMeteringEnabled = true
      guard recorder.record() else {
        phase = .idle
        message = "The recorder would not start."
        return
      }
      self.recorder = recorder
      takeURL = url
      elapsed = 0
      phase = .recording
      meter = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { _ in
        recorder.updateMeters()
        let power = recorder.averagePower(forChannel: 0)
        level = Double(pow(10, 0.05 * power))
        elapsed += 0.1
        if elapsed >= Self.maxSeconds { finish() }
      }
    } catch {
      phase = .idle
      message = error.localizedDescription
    }
  }

  private func finish(_ reason: VoiceoverTake.End = .stopAndPlace) {
    generation += 1
    stopTimers()
    recorder?.stop()
    recorder = nil
    level = 0
    guard let url = takeURL else {
      phase = .idle
      return
    }
    takeURL = nil
    let take = VoiceoverTake(url: url, directory: takeDir, branch: takeBranch,
                             start: takeStart, revision: takeRevision)
    take.finish(reason, in: store)
    phase = .idle
  }

  private func cancel() {
    finish(.cancel)
    message = "Take cancelled."
  }

  var body: some View {
    ScrollView {
      VStack(alignment: .leading, spacing: 12) {
        if !message.isEmpty {
          Text(message).textSelection(.enabled).foregroundStyle(StudioTheme.studioCyan)
        }
        GroupBox("Microphone") {
          VStack(alignment: .leading, spacing: 8) {
            switch phase {
            case .idle:
              Text("Records 48 kHz mono WAV at the current playhead.")
                .foregroundStyle(.secondary)
              Button("Record voiceover") { begin() }
            case .permission:
              ProgressView("Requesting microphone access…").controlSize(.small)
              Button("Cancel", action: cancel)
            case .countIn(let remaining):
              Text("Starting in \(remaining)…")
                .font(.system(size: 24, weight: .bold))
                .foregroundStyle(StudioTheme.studioCyan)
              Button("Cancel", action: cancel)
            case .recording:
              Text("Recording from frame \(takeStart)")
                .foregroundStyle(StudioTheme.studioCyan)
              ProgressView(value: min(level, 1))
              Text("\(Int(elapsed))s of \(Int(Self.maxSeconds))s max")
                .foregroundStyle(.secondary)
              HStack {
                Button("Stop & keep take") { finish() }
                Button("Cancel", action: cancel)
              }
            }
          }.padding(5)
        }
        if !takes.isEmpty {
          GroupBox("Takes") {
            VStack(alignment: .leading, spacing: 6) {
              ForEach(takes) { take in
                HStack {
                  Text(take.url.lastPathComponent).lineLimit(1).truncationMode(.middle)
                  Text("f\(take.start)").foregroundStyle(.secondary)
                  Spacer()
                  switch take.placement {
                  case .ready:
                    Button("Use take") { store.acceptVoiceover(take.id) }
                  case .placing:
                    ProgressView("Placing…").controlSize(.small)
                  case .placed:
                    Label("Placed", systemImage: "checkmark")
                  }
                  Button(take.placement == .placed ? "Dismiss" : "Discard") {
                    do { try store.discardVoiceover(take.id) }
                    catch { message = error.localizedDescription }
                  }.disabled(take.placement == .placing)
                }
              }
            }.padding(5)
          }
        }
      }
      .controlSize(.small).font(.system(size: 11)).padding(10)
    }
    .frame(maxWidth: .infinity)
    // Leaving Tools stops the microphone. Only an explicit Cancel deletes the WAV.
    .onDisappear { finish(.leavePanel) }
    .onChange(of: store.activeBranch) { _, _ in finish(.leavePanel) }
    .onChange(of: store.projectDir) { _, _ in finish(.leavePanel) }
  }
}
