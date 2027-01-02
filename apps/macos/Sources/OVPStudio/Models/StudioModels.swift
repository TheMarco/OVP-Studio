import SwiftUI
import AppKit

// ============================================================================
// Studio appearance
// ============================================================================

enum StudioTheme {
    private static func adaptive(_ r: CGFloat, _ g: CGFloat, _ b: CGFloat, light: UInt32) -> Color {
        Color(nsColor: NSColor(name: nil) { appearance in
            if appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua {
                return NSColor(srgbRed: r, green: g, blue: b, alpha: 1)
            }
            return NSColor(srgbRed: CGFloat(light >> 16) / 255,
                           green: CGFloat((light >> 8) & 255) / 255,
                           blue: CGFloat(light & 255) / 255, alpha: 1)
        })
    }
    static let bgVoid       = adaptive(0.075, 0.082, 0.098, light: 0xd7dce3) // #131519
    static let bgCanvas     = adaptive(0.094, 0.106, 0.125, light: 0xe4e8ee) // #181B20
    static let bgPanel      = adaptive(0.118, 0.129, 0.153, light: 0xf6f7fa) // #1E2127
    static let bgElevated   = adaptive(0.145, 0.161, 0.188, light: 0xffffff) // #252930
    static let bgHeader     = adaptive(0.169, 0.188, 0.220, light: 0xedf0f5) // #2B3038
    static let border       = adaptive(0.215, 0.239, 0.282, light: 0xa9b2bf) // #373D48
    static let borderSubtle = Color.primary.opacity(0.10)

    static let textPrimary   = adaptive(0.92, 0.94, 0.97, light: 0x151c28)
    static let textSecondary = adaptive(0.62, 0.66, 0.74, light: 0x36455a)
    static let textMuted     = adaptive(0.43, 0.47, 0.55, light: 0x526379)

    // Iconic Studio Accents
    static let studioCyan    = adaptive(0.149, 0.878, 0.722, light: 0x006957) // #26E0B8 (committed / active)
    static let studioBlue    = adaptive(0.235, 0.635, 0.961, light: 0x095dac) // #3CA2F5 (primary action / audio)
    static let timecodeGreen = adaptive(0.204, 0.961, 0.773, light: 0x00584a) // #34F5C5 (digital timecode)
    static let dangerRed     = adaptive(0.961, 0.255, 0.278, light: 0xb21725) // #F54147 (playhead / conflict / delete)
    static let pendingAmber  = adaptive(0.980, 0.765, 0.200, light: 0x805000) // #FAC333 (agent draft / pending)
    static let muteOrange    = adaptive(0.949, 0.514, 0.220, light: 0x973a00) // #F28338 (mute)
    static let meterGreen    = Color(red: 0.180, green: 0.840, blue: 0.450)
    static let meterYellow   = Color(red: 0.970, green: 0.780, blue: 0.190)
    static let meterRed      = Color(red: 0.960, green: 0.240, blue: 0.260)

    // Agent marks also appear as small text on bgHeader. Keep mint and coral
    // reserved for Studio selection and destructive controls.
    static let agentColors: [Color] = [
        studioBlue,
        adaptive(0.620, 0.470, 0.980, light: 0x6742ac),
        adaptive(242 / 255.0, 132 / 255.0, 218 / 255.0, light: 0x992575),
        adaptive(0.960, 0.650, 0.180, light: 0x8d4e00),
        adaptive(185 / 255.0, 220 / 255.0, 1, light: 0x275469),
        adaptive(0.530, 0.870, 0.300, light: 0x406514),
    ]

    static let trackColors: [Color] = [
        Color(red: 0.235, green: 0.635, blue: 0.961), // Video A: Studio Azure
        Color(red: 0.620, green: 0.470, blue: 0.980), // Video B: Electric Violet
        Color(red: 0.149, green: 0.878, blue: 0.722), // Audio 1: Mint-Cyan
        Color(red: 0.960, green: 0.650, blue: 0.180), // Audio 2: Warm Amber
        Color(red: 0.950, green: 0.390, blue: 0.420), // Coral Rose
        Color(red: 0.530, green: 0.870, blue: 0.300), // Lime Synth
    ]

    static func trackColor(_ index: Int) -> Color {
        trackColors[((index % trackColors.count) + trackColors.count) % trackColors.count]
    }
}

// ============================================================================
// Studio Modes, Tools & Tabs
// ============================================================================

enum WorkspaceMode: String, CaseIterable, Identifiable {
    case edit   = "Edit"
    case color  = "Color"
    case review = "Agent Review"
    var id: String { rawValue }

    var icon: String {
        switch self {
        case .edit:   return "film.stack"
        case .color:  return "circle.lefthalf.filled"
        case .review: return "checkmark.seal"
        }
    }
}

enum EditShortcuts {
    static let storageKey = "studio.editKeys.v2"

    static func load(_ defaults: UserDefaults = .standard) -> [String: String] {
        if let saved = defaults.dictionary(forKey: storageKey) as? [String: String] { return saved }
        guard var keys = defaults.dictionary(forKey: "studio.editKeys") as? [String: String],
              !keys.isEmpty else { return [:] }
        // The released preset used "b" as Trim's command ID. Respect legacy
        // swaps first, then give any displaced new commands a free letter.
        if let trim = keys.removeValue(forKey: "b") { keys["t"] = trim }
        let commands = ["j","k","l","v","c","y","s","i","o","t","b","m","f"]
        var used = Set(keys.values)
        let free = Array("btmfabcdefghijklmnopqrstuvwxyz").map(String.init)
        for id in commands where keys[id] == nil && !used.contains(id) { used.insert(id) }
        for id in commands where keys[id] == nil && keys.values.contains(id) {
            if let replacement = free.first(where: { !used.contains($0) }) {
                keys[id] = replacement
                used.insert(replacement)
            }
        }
        defaults.set(keys, forKey: storageKey)
        return keys
    }

    static func action(for key: String, mappings: [String: String]) -> String {
        if let action = mappings.first(where: { $0.value == key })?.key { return action }
        if mappings[key] != nil || (key == "r" && mappings["c"] != nil) { return "" }
        return key
    }
}

enum EditTool: String, CaseIterable, Identifiable {
    case select = "Select / Move"
    case trim   = "Trim Edge"
    case razor  = "Razor Split"
    case slip   = "Slip Source"
    var id: String { rawValue }

    var shortcut: String {
        let key: String
        switch self {
        case .select: key = "v"
        case .trim: key = "t"
        case .razor: key = "c"
        case .slip: key = "y"
        }
        return (EditShortcuts.load()[key] ?? key).uppercased()
    }

    var systemImage: String {
        switch self {
        case .select: return "cursorarrow"
        case .trim:   return "arrow.left.and.right.to.line"
        case .razor:  return "scissors"
        case .slip:   return "arrow.left.and.right.square"
        }
    }
}

enum SidebarTab: String, CaseIterable, Identifiable {
    case media      = "Media"
    case tools      = "Tools"
    case captions   = "CC"
    case transcript = "Script"
    case effects    = "Effects"
    case cuts       = "Cuts"
    case history    = "History"
    var id: String { rawValue }

    var icon: String {
        switch self {
        case .media:      return "film"
        case .tools:      return "slider.horizontal.3"
        case .captions:   return "captions.bubble"
        case .transcript: return "text.quote"
        case .effects:    return "wand.and.stars"
        case .cuts:       return "rectangle.stack"
        case .history:    return "clock.arrow.circlepath"
        }
    }
}

enum RightPanelTab: String, CaseIterable, Identifiable {
    case inspector = "Inspector"
    case motion = "Motion"
    case review    = "Agent Review"
    var id: String { rawValue }

    var icon: String {
        switch self {
        case .inspector: return "slider.horizontal.3"
        case .motion: return "waveform"
        case .review:    return "sparkles.rectangle.stack"
        }
    }
}

enum TimeDisplayFormat: String, CaseIterable, Identifiable {
    case smpte   = "SMPTE"
    case frames  = "Frames"
    case samples = "48 kHz Samples"
    var id: String { rawValue }
}

enum MonitorOverlayMode: String, CaseIterable, Identifiable {
    case none      = "Off"
    case transform = "Transform"
    case crop      = "Crop"
    var id: String { rawValue }

    var icon: String {
        switch self {
        case .none:      return "viewfinder"
        case .transform: return "arrow.up.left.and.down.right.magnifyingglass"
        case .crop:      return "crop"
        }
    }
}

struct TimelineDragPreview: Equatable {
    var activeClipId: String
    var linkGroup: String?
    var moveDeltaFrames: Int64 = 0
    var targetTrackId: String? = nil
    var headTrimDeltaFrames: Int64 = 0
    var tailTrimDeltaFrames: Int64 = 0
    var snapGuideFrame: Int64? = nil
}

struct FilmstripPayload: Codable {
    let width: Int
    let height: Int
    let frames: [String]
}

struct KeyframeEntry: Equatable, Identifiable {
    var at: Int64
    var value: Double
    var toNext: String
    var generated = false
    var id: Int64 { at }
}

struct ClipTransformValues: Equatable {
    var x: Double = 0
    var y: Double = 0
    var scale: Double = 1
    var rotation: Double = 0
    var effectId: String? = nil
}

struct ClipCropValues: Equatable {
    var left: Double = 0
    var right: Double = 0
    var top: Double = 0
    var bottom: Double = 0
    var effectId: String? = nil
}

struct ClipGradeValues: Equatable {
    var liftR: Double = 0
    var liftG: Double = 0
    var liftB: Double = 0
    var gammaR: Double = 1
    var gammaG: Double = 1
    var gammaB: Double = 1
    var gainR: Double = 1
    var gainG: Double = 1
    var gainB: Double = 1
    var temp: Double = 0
    var tint: Double = 0
    var saturation: Double = 1
    var contrast: Double = 1
    var effectId: String? = nil

    func asParamsDict() -> [String: Double] {
        [
            "liftR": liftR, "liftG": liftG, "liftB": liftB,
            "gammaR": gammaR, "gammaG": gammaG, "gammaB": gammaB,
            "gainR": gainR, "gainG": gainG, "gainB": gainB,
            "temp": temp, "tint": tint,
            "saturation": saturation, "contrast": contrast,
        ]
    }
}

enum ScopeMode: String, CaseIterable, Identifiable {
    case waveform    = "Luma"
    case parade      = "RGB Parade"
    case vectorscope = "Vectorscope"
    var id: String { rawValue }
}

struct TextStyleModel: Codable, Equatable {
    var family: String
    var fontHash: String
    var sizePx: Double
    var rgba: String
    var align: String
}

struct VideoScopesPayload: Codable {
    let waveWidth: Int
    let waveHeight: Int
    let paradeWidth: Int
    let paradeHeight: Int
    let vectorSize: Int
    let lumaWaveBase64: String
    let rgbParadeBase64: String
    let vectorscopeBase64: String
}

struct VideoScopesData: Equatable {
    let waveWidth: Int
    let waveHeight: Int
    let paradeWidth: Int
    let paradeHeight: Int
    let vectorSize: Int
    let lumaWave: [UInt8]
    let rgbParade: [UInt8]
    let vectorscope: [UInt8]

    init?(payload: VideoScopesPayload) {
        guard let lw = Data(base64Encoded: payload.lumaWaveBase64),
              let rp = Data(base64Encoded: payload.rgbParadeBase64),
              let vs = Data(base64Encoded: payload.vectorscopeBase64) else { return nil }
        self.waveWidth = payload.waveWidth
        self.waveHeight = payload.waveHeight
        self.paradeWidth = payload.paradeWidth
        self.paradeHeight = payload.paradeHeight
        self.vectorSize = payload.vectorSize
        self.lumaWave = [UInt8](lw)
        self.rgbParade = [UInt8](rp)
        self.vectorscope = [UInt8](vs)
    }
}

struct ProxyStatusPayload: Codable {
    let useProxies: Bool
    let ready: [String: Bool]
}

struct ProxyInfoPayload: Codable {
    let assetSha256: String
    let proxyPath: String
    let codec: String
    let sizeBytes: UInt64
    let elapsedMs: UInt64
}

struct LossEntryModel: Codable, Identifiable, Equatable {
    let severity: String
    let path: String
    let feature: String
    let detail: String
    var id: String { "\(severity)_\(path)_\(feature)" }
}

struct LossReportModel: Codable, Equatable {
    let format: String
    let direction: String
    let preservedTracks: Int
    let preservedClips: Int
    let preservedTransitions: Int
    let preservedMarkers: Int
    let losses: [LossEntryModel]
}

struct InterchangeExportPayload: Codable {
    let outputPath: String
    let lossReport: LossReportModel
}

struct InterchangeImportPayload: Codable {
    let projectDir: String
    let project: ProjectModel
    let inspect: InspectModel
    let lossReport: LossReportModel
}

struct HandoffExportPayload: Codable {
    let manifestPath: String
    let payloadPath: String
    let targetApp: String
}

struct HandoffReturnPayload: Decodable {
    let proposal: ProposalModel
    let trimmedSamples: Int64?
}

struct BranchMergeStagedPayload: Codable {
    let proposal: ProposalModel
    let sourceBranch: String
    let targetBranch: String
    let commitRevisions: [Int64]
    let operationCount: Int
}

struct JobRecordModel: Codable, Identifiable, Equatable {
    let jobId: String
    let idempotencyKey: String
    let state: String
    let createdAt: String
    let outputUri: String?
    var id: String { jobId }
}

struct JobsListPayload: Codable {
    let jobs: [JobRecordModel]
}

struct OcioLoadedModel: Codable, Equatable {
    let configHash: String
    let profileVersion: String
    let display: String
    let view: String
    let lutLoaded: Bool
    let active: Bool
}

struct VerifiedPluginModel: Codable, Identifiable, Equatable {
    let id: String
    let name: String
    let version: String
    let license: String
    let packageHash: String
}

struct PluginsScanPayload: Codable {
    let pluginsDir: String
    let plugins: [VerifiedPluginModel]
}

// ============================================================================
// OVP V4 Engine Codable Models (1:1 with libovp_engine.dylib)
// ============================================================================

struct FfiEnvelope<T: Decodable>: Decodable {
    let ok: Bool
    let data: T?
    let error: FfiErrorPayload?
}

struct FfiErrorPayload: Decodable {
    let code: String?
    let message: String?
}

struct WireRational: Codable, Equatable, Hashable {
    var n: Int64
    var d: Int64

    var seconds: Double {
        d == 0 ? 0 : Double(n) / Double(d)
    }

    var fpsString: String {
        String(format: "%.3f", seconds)
    }
}

struct StreamModel: Codable, Equatable {
    let kind: String
    let index: Int?
    let timeBase: WireRational?
    let duration: WireRational?
    let startOffset: WireRational?
    let width: Int?
    let height: Int?
    let nominalFps: WireRational?
    let cadence: String?
    let color: String?
    let sampleRate: Int?
    let channels: Int?
    let layout: String?
}

struct ProvenanceModel: Codable, Equatable {
    let origin: String
    let parents: [String]
}

struct AssetModel: Codable, Equatable {
    let extensions: [String: AnyCodable]?
    var assumedColor: Bool {
        guard case .object(let probe) = extensions?["ovp.probe"] else { return false }
        return probe["assumedColor"] == .bool(true)
    }
    let name: String
    let uri: String
    let sha256: String
    let streams: [String: StreamModel]
    let provenance: ProvenanceModel
}

struct TrackMixModel: Codable, Equatable {
    var gainDb: Double
    var pan: Double
}

struct TrackModel: Codable, Equatable {
    var name: String
    var kind: String
    var locked: Bool
    var enabled: Bool
    var mix: TrackMixModel?
}

struct EffectModel: Codable, Equatable {
    var type: String
    var version: String
    var enabled: Bool
    var params: [String: AnyCodable]
    var packageHash: String? = nil
}

struct ClipFadesModel: Codable, Equatable {
    var head: Int64?
    var tail: Int64?
}

struct ClipSourceModel: Codable, Equatable {
    var sequenceId: String? = nil
    let kind: String
    let assetId: String?
    let streamId: String?
    let brief: String?
    let text: String?
    let styleId: String?
}

struct ClipModel: Codable, Equatable {
    var name: String
    var trackId: String
    var source: ClipSourceModel
    var start: Int64
    var length: Int64
    var sourceIn: WireRational
    var speed: WireRational
    var enabled: Bool
    var effects: [String: EffectModel]
    var effectOrder: [String]
    var linkGroup: String?
    var fades: ClipFadesModel?
}

struct TransitionModel: Codable, Equatable {
    let kind: AnyCodable
    let left: String
    let right: String
    let before: Int64
    let after: Int64
}

struct TimelineMarker: Codable, Equatable {
    let frame: Int64
    let label: String
    var length: Int? = nil
    var kind: String? = nil
}

struct SequenceModel: Codable, Equatable {
    var markers: [String: TimelineMarker]? = nil
    var name: String
    var fps: WireRational
    var width: Int
    var height: Int
    var trackOrder: [String]
    var tracks: [String: TrackModel]
    var clips: [String: ClipModel]
    var transitions: [String: TransitionModel]
    var extensions: [String: AnyCodable]?
}

struct ProjectModel: Codable, Equatable {
    let format: String
    let schemaVersion: String
    let projectId: String
    var revision: Int64
    let name: String
    let blendSpace: String
    let audioRate: Int64
    let mainSequenceId: String
    let assets: [String: AssetModel]
    var sequences: [String: SequenceModel]
    let styles: [String: TextStyleModel]?
}

struct ClipUpdates: Decodable {
    let projectId: String
    let sequenceId: String
    let revision: Int64
    let transactionId: String
    let changes: [String: ClipModel?]
}

struct InspectModel: Codable, Equatable {
    let storageRequired: Bool?
    let offlineAssets: [String]?
    let warning: String?
    let projectId: String
    let branchId: String
    let revision: Int64
    let name: String
    let mainSequenceId: String
    let sequenceIds: [String]
    let branches: [String]
}

struct OpenProjectPayload: Codable {
    let projectDir: String
    let project: ProjectModel
    let inspect: InspectModel
}

struct ReceiptModel: Codable, Identifiable, Equatable {
    let actor: String
    let timestamp: String?
    let transactionId: String
    let status: String
    let resultDigest: String
    let pathCount: Int?
    let previousRevision: Int64
    let revision: Int64
    let paths: [String]
    let rebasedFrom: Int64?
    let runId: String?
    let approvedBy: String?
    let branchId: String?

    var id: String { "\(revision)_\(transactionId)" }
}

struct ProposalModel: Codable, Identifiable, Equatable {
    let projectId: String
    let branchId: String
    let proposalId: String
    let runId: String
    let author: String
    let baseRevision: Int64
    let status: String
    let transactionDigest: String
    let reviewer: String?
    let reason: String?
    let receipt: ReceiptModel?

    var id: String { proposalId }
}

struct ReviewResultModel: Codable, Equatable {
    let proposalId: String
    let expectedRevision: Int64
    let requestDigest: String
    let author: String
    let runId: String
    let reviewDigest: String
    let resultDigest: String?
    let paths: [String]?
    let pathCount: Int?
    let conflict: String?
    let warnings: [String]?
}

struct BranchCompareModel: Codable, Equatable {
    let branchId: String
    let targetBranchId: String
    let branchHeadRevision: Int64
    let targetHeadRevision: Int64
    let pathCount: Int
    let summary: [String]
    struct Change: Codable, Equatable { let path: String }
    let changes: [Change]
}

enum AgentClient: String, CaseIterable, Identifiable {
    case desktop, claude, cursor, codex
    var id: String { rawValue }
    var name: String {
        switch self {
        case .desktop: "Claude Desktop"
        case .claude: "Claude Code"
        case .cursor: "Cursor"
        case .codex: "Codex"
        }
    }
    var restart: String {
        switch self {
        case .claude: "Start a new Claude Code session."
        case .codex: "Restart Codex or start a new Codex session."
        default: "Quit and reopen \(name)."
        }
    }
}

struct AgentRequest: Decodable, Equatable, Identifiable {
    let id: String
    let name: String
    let launcher: String
    let project: String
    // Absent on the initial connection prompt.
    var files: [String]?
    var imported: Int?
    var exportCut: String?
    var revision: Int?
    var preset: String?
}

enum AgentAccessMode: String, Codable, CaseIterable, Identifiable {
    case supervised
    case trusted
    case autonomous
    var id: String { rawValue }

    var title: String {
        switch self {
        case .supervised: return "Supervised"
        case .trusted: return "Trusted"
        case .autonomous: return "Autonomous"
        }
    }

    var blurb: String {
        switch self {
        case .supervised:
            return "Review each import, shader installation, export and edit to Original."
        case .trusted:
            return "Install validated shaders and export new movies to Exports. New edits open as a playable alternate cut. You choose what goes into the Original Cut."
        case .autonomous:
            return "Install validated shaders, export new movies to Exports and edit the Original Cut directly. You can undo edits in History."
        }
    }
}

struct GrantAccess: Codable, Equatable {
    var mode: AgentAccessMode
    var mediaFolder: String?
    var untilRevoked: Bool?
}

struct GrantModel: Codable, Identifiable, Equatable {
    let pairingId: String
    let pending: Bool
    let desktopClient: String?
    let actor: String
    let projectId: String
    let allowedBranches: [String]
    let capabilities: [String]
    let expiresAt: String
    let revoked: Bool
    var access: GrantAccess?

    var id: String { pairingId }
    var displayName: String {
        guard desktopClient != nil, actor.hasPrefix("agent_") else { return actor }
        return actor.split(separator: "_").dropFirst().dropLast().joined(separator: " ")
    }
    // Disambiguate identical display names without revealing launcher paths.
    // Use the smallest unique public ID prefix, with a minimum of six digits.
    func connectionTag(in grants: [GrantModel]) -> String? {
        let peers = grants.filter { $0.pairingId != pairingId && $0.displayName == displayName }
        guard !peers.isEmpty else { return nil }
        var length = 6
        while length < pairingId.count && peers.contains(where: { $0.pairingId.hasPrefix(pairingId.prefix(length)) }) {
            length += 1
        }
        return pairingId.prefix(length).uppercased()
    }
    func active(at date: Date) -> Bool {
        !pending && !revoked && (expiration ?? .distantPast) > date
    }
    var expiration: Date? {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return formatter.date(from: expiresAt) ?? ISO8601DateFormatter().date(from: expiresAt)
    }
    /// Grants saved before access metadata shipped predate unattended editing: treat them as Supervised.
    var effectiveMode: AgentAccessMode { access?.mode ?? .supervised }
    var effectiveFolder: String? {
        guard let folder = access?.mediaFolder, !folder.isEmpty else { return nil }
        return folder
    }
    var isUntilRevoked: Bool { access?.untilRevoked ?? false }
    var accessSummary: String {
        var parts = [effectiveMode.title]
        if let folder = effectiveFolder { parts.append(URL(fileURLWithPath: folder).lastPathComponent) }
        return parts.joined(separator: " · ")
    }
}

struct InspectorControlSpec: Codable, Equatable {
    let min: Double
    let max: Double
    let `default`: Double
    let step: Double
    let unit: String
}

struct InspectorEffectSpec: Codable, Equatable {
    let version: String
    let target: String
    let controls: [String: InspectorControlSpec]
}

struct WaveformTileModel: Codable, Equatable {
    let samplesPerBin: Int
    let peaks: [Float]
    let rms: [Float]
}

struct AudioSpanModel: Codable, Equatable {
    let startSample: Int64
    let endSample: Int64
}

struct AudioAnalysisModel: Codable, Equatable {
    let startSample: Int64
    let endSample: Int64
    let analysisVersion: String
    let integratedLufs: Double?
    let truePeakDbtp: Double?
    let silence: [AudioSpanModel]
}

struct MetalPresentTelemetry: Codable, Equatable {
    let frame: Int64
    let revision: Int64
    let width: Int
    let height: Int
    let gpuDevice: String
    let gpuMs: Double
    let zeroCopyFrames: Int64
    let comparing: Bool
    let warnings: [String]
}

struct ThumbnailPayload: Codable {
    let width: Int
    let height: Int
    let pngBase64: String
}

struct TransportPollModel: Codable, Equatable {
    let playing: Bool
    let positionSamples: Int64
    let frame: Int64
    let underruns: UInt64
    let peakL: Float
    let peakR: Float
    let rmsL: Float
    let rmsR: Float
    let clipped: Bool
}

struct PreflightModel: Codable, Equatable {
    let sequenceId: String
    let renderDigest: String
    let totalFrames: Int64
    let totalAudioSamples: Int64
    let hasAudio: Bool
    let verifiedAssets: [String]
    let warnings: [String]
}

struct ExportReportModel: Codable, Equatable {
    let outputPath: String
    let preset: String
    let projectRevision: Int64
    let renderDigest: String
    let sequenceId: String
    let width: Int
    let height: Int
    let frames: Int64
    let audioSamples: Int64
    let gpuDevice: String
    let verifiedDecodedFrames: Int64
    let elapsedMs: UInt64
}

struct ExternalEdit: Codable, Equatable {
    let status: String
    let digest: String?
    let expectedRevision: Int64?
    let fileRevision: Int64?
    let diagnostic: String?
    struct Change: Codable, Equatable { let path: String }
    let changes: [Change]?
}

struct ExternalResolution: Decodable {
    let revision: Int64
    let branchId: String?
    let pending: String?
}

struct ExternalChangesModel: Codable, Equatable {
    var external: ExternalEdit? = nil
    let revision: Int64
    let branchCount: Int
    let proposalCount: Int
    let pendingIds: [String]
    let acceptedCount: Int
    let rejectedCount: Int
}

struct BounceWavPayload: Codable {
    let wavPath: String
    let startSample: Int64
    let endSample: Int64
    let sampleRate: Int64
    let peakLinear: Float
}

struct ProposalDraftOverlay: Identifiable, Equatable {
    let id: String
    let trackId: String
    let clipId: String
    let hatchStartFrame: Int64
    let hatchEndFrame: Int64
    let proposedEdgeFrame: Int64
}

// Generic JSON value wrapper for dynamic effect parameters
enum AnyCodable: Codable, Equatable {
    case number(Double)
    case int(Int64)
    case bool(Bool)
    case string(String)
    case object([String: AnyCodable])
    case array([AnyCodable])
    case null

    init(from decoder: Decoder) throws {
        let c = try decoder.singleValueContainer()
        if c.decodeNil() { self = .null; return }
        if let b = try? c.decode(Bool.self) { self = .bool(b); return }
        if let i = try? c.decode(Int64.self) { self = .int(i); return }
        if let d = try? c.decode(Double.self) { self = .number(d); return }
        if let s = try? c.decode(String.self) { self = .string(s); return }
        if let arr = try? c.decode([AnyCodable].self) { self = .array(arr); return }
        if let obj = try? c.decode([String: AnyCodable].self) { self = .object(obj); return }
        self = .null
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.singleValueContainer()
        switch self {
        case .number(let d): try c.encode(d)
        case .int(let i):    try c.encode(i)
        case .bool(let b):   try c.encode(b)
        case .string(let s): try c.encode(s)
        case .array(let a):  try c.encode(a)
        case .object(let o): try c.encode(o)
        case .null:          try c.encodeNil()
        }
    }

    var doubleValue: Double? {
        switch self {
        case .number(let d): return d
        case .int(let i):    return Double(i)
        default:             return nil
        }
    }

    var stringValue: String? {
        if case .string(let s) = self { return s }
        return nil
    }
}

// ============================================================================
// Exact V4 Rational Timecode & B(f) Helpers
// ============================================================================

let ovpAudioRate: Int64 = 48_000

func frameSample(_ frame: Int64, fps: WireRational) -> Int64 {
    guard fps.n > 0, fps.d > 0 else { return 0 }
    // B(f) = floor(f * 48000 * fps.d / fps.n), including negative frames.
    // Divide whole seconds first so even large rational rates fit on macOS 14.
    let divisor = UInt64(fps.n), rate = UInt64(ovpAudioRate)
    let product = frame.magnitude.multipliedFullWidth(by: UInt64(fps.d))
    let limit: Int64 = frame < 0 ? .min : .max
    guard product.high < divisor else { return limit }
    let (seconds, remainder) = divisor.dividingFullWidth(product)
    guard seconds <= UInt64(Int64.max) / rate else { return limit }
    let (samples, fraction) = divisor.dividingFullWidth(remainder.multipliedFullWidth(by: rate))
    let magnitude = seconds * rate + samples
    guard magnitude <= UInt64(Int64.max) else { return limit }
    return frame < 0 ? -Int64(magnitude) - (fraction == 0 ? 0 : 1) : Int64(magnitude)
}

func sampleToFrame(_ sample: Int64, fps: WireRational) -> Int64 {
    guard fps.d > 0 else { return 0 }
    let f = (Double(sample) * Double(fps.n)) / (Double(ovpAudioRate) * Double(fps.d))
    let rounded = f.rounded()
    return Int64(exactly: rounded) ?? (rounded < 0 ? .min : .max)
}

// Sequence duration includes the last partial picture frame of an audio tail.
// Clip handles still snap to the nearest picture frame.
func audioEndFrame(_ endSample: Int64, fps: WireRational) -> Int64 {
    guard endSample > 0, fps.n > 0, fps.d > 0 else { return 0 }
    let nearest = sampleToFrame(endSample, fps: fps)
    if nearest < .max, frameSample(nearest, fps: fps) < endSample { return nearest + 1 }
    if nearest > 0, frameSample(nearest - 1, fps: fps) >= endSample { return nearest - 1 }
    return nearest
}

func formatSmpte(_ frame: Int64, fps: WireRational, format: TimeDisplayFormat = .smpte) -> String {
    switch format {
    case .frames:
        return String(format: "%05d f", max(0, frame))
    case .samples:
        let s = frameSample(max(0, frame), fps: fps)
        return "\(s) smp"
    case .smpte:
        let nominal = max(1, Int((Double(fps.n) / Double(max(1, fps.d))).rounded()))
        let safe = max(0, Int(frame))
        let ff = safe % nominal
        let totalSec = safe / nominal
        let ss = totalSec % 60
        let totalMin = totalSec / 60
        let mm = totalMin % 60
        let hh = totalMin / 60
        return String(format: "%02d:%02d:%02d:%02d", hh, mm, ss, ff)
    }
}

func clipFrameBounds(_ clip: ClipModel, in seq: SequenceModel) -> (start: Int64, end: Int64) {
    if seq.tracks[clip.trackId]?.kind == "audio" {
        return (sampleToFrame(clip.start, fps: seq.fps), sampleToFrame(clip.start + clip.length, fps: seq.fps))
    }
    return (clip.start, clip.start + clip.length)
}

func sequenceTotalFrames(_ seq: SequenceModel) -> Int64 {
    var maxF: Int64 = 1
    for clip in seq.clips.values {
        let end = clip.start + clip.length
        let frames = seq.tracks[clip.trackId]?.kind == "audio" ? audioEndFrame(end, fps: seq.fps) : end
        maxF = max(maxF, frames)
    }
    return maxF
}

// ============================================================================
// V4 Keyframe Curve Evaluation Helpers (exact match with ovp-domain::eval_param)
// ============================================================================

func extractKeyframes(from raw: AnyCodable?) -> [KeyframeEntry] {
    guard case .object(let dict) = raw,
          case .array(let arr) = dict["keys"] else { return [] }
    var keys: [KeyframeEntry] = []
    for item in arr {
        guard case .object(let k) = item else { continue }
        let at: Int64 = {
            if case .int(let i) = k["at"] { return i }
            if case .number(let d) = k["at"] { return Int64(d.rounded()) }
            return 0
        }()
        let val = k["value"]?.doubleValue ?? 0
        let toNext: String = {
            if case .string(let s) = k["toNext"] { return s }
            return "linear"
        }()
        let generated = k["generated"] == .bool(true)
        keys.append(KeyframeEntry(at: at, value: val, toNext: toNext, generated: generated))
    }
    return keys.sorted { $0.at < $1.at }
}

func evaluateParamValue(_ raw: AnyCodable?, at localFrame: Int64, default defaultValue: Double) -> Double {
    guard let raw else { return defaultValue }
    if let scalar = raw.doubleValue { return scalar }
    return sampleKeyframes(extractKeyframes(from: raw), at: localFrame) ?? defaultValue
}

// A held interval ends exactly at the incoming key, as in ovp_domain::sample_curve.
func sampleKeyframes(_ keys: [KeyframeEntry], at frame: Int64) -> Double? {
    guard let i = keys.firstIndex(where: { $0.at > frame }) else { return keys.last?.value }
    if i == 0 { return keys[0].value }
    let a = keys[i - 1], b = keys[i]
    if a.toNext == "hold" { return a.value }
    let t = Double(frame - a.at) / Double(b.at - a.at)
    return a.value * (1 - t) + b.value * t
}

func settingKeyframe(_ keys: [KeyframeEntry], at frame: Int64, value: Double) -> [String: [[String: Any]]] {
    var updated = keys
    let index = keys.firstIndex(where: { $0.at >= frame }) ?? keys.count
    if index < keys.count && keys[index].at == frame {
        updated[index].value = value
        updated[index].generated = false
    } else {
        // Splitting a hold must not turn the rest of it into a ramp.
        let mode = index > 0 ? keys[index - 1].toNext : "linear"
        updated.insert(KeyframeEntry(at: frame, value: value, toNext: mode), at: index)
    }
    return keyframeWire(updated)
}

func shaderKeyframes(_ value: Any?) -> [KeyframeEntry] {
    guard let dict = value as? [String: Any], let keys = dict["keys"] as? [[String: Any]] else { return [] }
    return keys.compactMap { item in
        guard let at = item["at"] as? NSNumber, let value = item["value"] as? NSNumber else { return nil }
        return KeyframeEntry(at: at.int64Value, value: value.doubleValue,
                             toNext: item["toNext"] as? String ?? "linear",
                             generated: item["generated"] as? Bool ?? false)
    }
}

func keyframeWire(_ keys: [KeyframeEntry]) -> [String: [[String: Any]]] {
    return ["keys": keys.map { key in
        var row: [String: Any] = ["at": key.at, "value": key.value, "toNext": key.toNext]
        if key.generated { row["generated"] = true }
        return row
    }]
}

func allClipKeyframeFrames(_ clip: ClipModel) -> [Int64] {
    var set = Set<Int64>()
    for fxId in clip.effectOrder {
        guard let fx = clip.effects[fxId], fx.enabled else { continue }
        for raw in fx.params.values {
            for k in extractKeyframes(from: raw) {
                set.insert(k.at)
            }
        }
    }
    return set.sorted()
}

func clipTransformValues(_ clip: ClipModel, at localFrame: Int64) -> ClipTransformValues {
    var out = ClipTransformValues()
    for fxId in clip.effectOrder {
        guard let fx = clip.effects[fxId], fx.enabled, fx.type == "core.transform" else { continue }
        out.effectId = fxId
        out.x = evaluateParamValue(fx.params["x"], at: localFrame, default: 0)
        out.y = evaluateParamValue(fx.params["y"], at: localFrame, default: 0)
        out.scale = evaluateParamValue(fx.params["scale"], at: localFrame, default: 1)
        out.rotation = evaluateParamValue(fx.params["rotation"], at: localFrame, default: 0)
    }
    return out
}

func clipCropValues(_ clip: ClipModel, at localFrame: Int64) -> ClipCropValues {
    var out = ClipCropValues()
    for fxId in clip.effectOrder {
        guard let fx = clip.effects[fxId], fx.enabled, fx.type == "core.crop" else { continue }
        out.effectId = fxId
        out.left = evaluateParamValue(fx.params["left"], at: localFrame, default: 0)
        out.right = evaluateParamValue(fx.params["right"], at: localFrame, default: 0)
        out.top = evaluateParamValue(fx.params["top"], at: localFrame, default: 0)
        out.bottom = evaluateParamValue(fx.params["bottom"], at: localFrame, default: 0)
    }
    return out
}

func clipGradeValues(_ clip: ClipModel, at localFrame: Int64) -> ClipGradeValues {
    var out = ClipGradeValues()
    for fxId in clip.effectOrder {
        guard let fx = clip.effects[fxId], fx.enabled, fx.type == "color.grade" else { continue }
        out.effectId = fxId
        out.liftR = evaluateParamValue(fx.params["liftR"], at: localFrame, default: 0)
        out.liftG = evaluateParamValue(fx.params["liftG"], at: localFrame, default: 0)
        out.liftB = evaluateParamValue(fx.params["liftB"], at: localFrame, default: 0)
        out.gammaR = evaluateParamValue(fx.params["gammaR"], at: localFrame, default: 1)
        out.gammaG = evaluateParamValue(fx.params["gammaG"], at: localFrame, default: 1)
        out.gammaB = evaluateParamValue(fx.params["gammaB"], at: localFrame, default: 1)
        out.gainR = evaluateParamValue(fx.params["gainR"], at: localFrame, default: 1)
        out.gainG = evaluateParamValue(fx.params["gainG"], at: localFrame, default: 1)
        out.gainB = evaluateParamValue(fx.params["gainB"], at: localFrame, default: 1)
        out.temp = evaluateParamValue(fx.params["temp"], at: localFrame, default: 0)
        out.tint = evaluateParamValue(fx.params["tint"], at: localFrame, default: 0)
        out.saturation = evaluateParamValue(fx.params["saturation"], at: localFrame, default: 1)
        out.contrast = evaluateParamValue(fx.params["contrast"], at: localFrame, default: 1)
    }
    return out
}

func clipLutInfo(_ clip: ClipModel, at localFrame: Int64) -> (effectId: String?, path: String, intensity: Double) {
    for fxId in clip.effectOrder {
        guard let fx = clip.effects[fxId], fx.enabled, fx.type == "color.lut" else { continue }
        let p = fx.params["lutPath"]?.stringValue ?? ""
        let inten = evaluateParamValue(fx.params["intensity"], at: localFrame, default: 1.0)
        return (fxId, p, inten)
    }
    return (nil, "", 1.0)
}

struct TranscriptWord: Identifiable, Equatable, Codable {
    let id: String
    let text: String
    let startSec: Double
    let endSec: Double
    let startSample: Int64
    let endSample: Int64
    let startFrame: Int64
    let endFrame: Int64
    let confidence: Float

    var isFiller: Bool {
        let lower = text.lowercased().trimmingCharacters(in: .punctuationCharacters)
        return ["um", "uh", "erm", "like", "you know", "basically", "actually"].contains(lower)
    }
}
