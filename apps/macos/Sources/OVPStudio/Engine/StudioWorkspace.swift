import AppKit
import Observation

struct RecentProject: Codable, Identifiable {
    let path: String
    let projectId: String
    let name: String
    var cut: String
    var id: String { path }
}

/// Tabs are independent editing sessions. The empty store owns the app listener
/// on the Projects screen, where no project or cut should receive agent calls.
@MainActor @Observable
final class StudioWorkspace {
    private static let recentKey = "studio.recentProjects"
    private let defaults: UserDefaults
    private let connectAgents: Bool
    private let home = StudioStore()
    private var started = false
    private(set) var tabs: [StudioStore] = []
    private(set) var active: StudioStore?
    private(set) var recent: [RecentProject]
    var message: String?
    var showingHelp = false
    var current: StudioStore { active ?? home }

    init(defaults: UserDefaults = .standard, connectAgents: Bool = true) {
        self.defaults = defaults
        self.connectAgents = connectAgents
        let data = defaults.data(forKey: Self.recentKey) ?? Data()
        recent = (try? JSONDecoder().decode([RecentProject].self, from: data)) ?? []
    }

    func start() {
        guard !started else { return }
        started = true
        home.bootEngine()
        if connectAgents { home.startAgentBridge() }
    }

    func shutdown() {
        rememberCut()
        for tab in tabs { tab.shutdownEngine() }
        home.shutdownEngine()
    }

    private func persist() {
        defaults.set(try? JSONEncoder().encode(recent), forKey: Self.recentKey)
    }

    func forget(_ item: RecentProject) {
        recent.removeAll { $0.path == item.path }
        persist()
    }

    func clearRecent() {
        recent = []
        persist()
    }

    func rememberCut() {
        guard let active, let index = recent.firstIndex(where: { $0.path == active.projectDir }),
              recent[index].cut != active.activeBranch else { return }
        recent[index].cut = active.activeBranch
        persist()
    }

    private func record(_ store: StudioStore) {
        guard let project = store.project, !store.isDemo else { return }
        recent.removeAll { $0.path == store.projectDir }
        recent.insert(RecentProject(path: store.projectDir, projectId: project.projectId,
                                    name: project.name, cut: store.activeBranch), at: 0)
        recent = Array(recent.prefix(12))
        persist()
    }

    private func canLeave(_ tab: StudioStore?) -> Bool {
        guard let tab else { return true }
        guard tab.canLeaveProject else {
            message = "Finish the current edit, import or export before switching projects."
            return false
        }
        guard !tab.showSettingsSheet, !tab.showPairingSheet, !tab.showExportSheet, !tab.showNewBranchSheet,
              !tab.showAddTitleSheet, !tab.showLossReportSheet, !tab.showSuiteSheet,
              tab.shaderToReview == nil, tab.rejectTargetProposalId == nil else { return false }
        return true
    }

    func select(_ next: StudioStore?) {
        guard next !== active, canLeave(active) else { return }
        if let next, !tabs.contains(where: { $0 === next }) { return }
        let previous = current
        rememberCut()
        active?.parkProject()
        active = next
        message = nil
        current.focusProject(from: previous, connectAgents: connectAgents)
        if let next { record(next) }
    }

    func cycle(_ step: Int) {
        guard !tabs.isEmpty else { return }
        let index = tabs.firstIndex { $0 === active } ?? (step > 0 ? -1 : 0)
        select(tabs[(index + step + tabs.count) % tabs.count])
    }

    func close(_ tab: StudioStore) {
        guard let index = tabs.firstIndex(where: { $0 === tab }), canLeave(tab) else { return }
        if active === tab {
            let neighbor = index + 1 < tabs.count ? tabs[index + 1] : (index > 0 ? tabs[index - 1] : nil)
            select(neighbor)
        }
        tabs.remove(at: index)
        tab.shutdownEngine()
    }

    func openPanel() {
        guard canLeave(active), let url = StudioStore.chooseProject() else { return }
        open(url)
    }

    func newPanel() {
        guard canLeave(active), let (url, replacement, format) = StudioStore.chooseNewProject() else { return }
        create(at: url, replacing: replacement, format: format)
    }

    private func prepare(_ load: (StudioStore) -> Void) {
        start()
        message = nil
        let tab = StudioStore()
        tab.bootEngine()
        load(tab)
        guard let project = tab.project else {
            message = tab.errorMessage // nil for Cancel
            tab.shutdownEngine()
            return
        }
        if let last = recent.first(where: { $0.path == tab.projectDir && $0.projectId == project.projectId }),
           last.cut != "main", tab.inspect?.branches.contains(last.cut) == true {
            tab.switchBranch(last.cut)
        }
        tabs.append(tab)
        select(tab)
    }

    func openFromFinder(_ url: URL) {
        guard url.isFileURL else { return }
        let ext = url.pathExtension.lowercased()
        switch ext {
        case "ovp":
            open(url)
        case "aaf", "otio", "fcpxml", "prproj":
            guard canLeave(active) else { return }
            prepare { $0.importInterchange(url, format: ext) }
        case "cube":
            guard let active, let id = active.selectedClipId, active.selectedClip != nil else {
                message = "Select a clip before opening a LUT."
                return
            }
            guard canLeave(active) else { return }
            active.importCubeLut(url, clipId: id)
        default:
            // Media imports need a real project directory. Cancel never falls back
            // to the home store or a different tab.
            if active == nil { newPanel() }
            guard let active else { return }
            switch ext {
            case "srt", "vtt": active.importTranscript(url)
            case "ocio": active.loadOcioConfig(url)
            case "ovpshader":
                guard canLeave(active) else { return }
                active.shaderToReview = StudioStore.ShaderReview(url: url)
            default:
                active.importMediaURL(url, autoAppend: true)
            }
        }
    }

    func open(_ url: URL) {
        guard canLeave(active) else { return }
        let location = url.standardizedFileURL.resolvingSymlinksInPath()
        if let existing = tabs.first(where: {
            let path = URL(fileURLWithPath: $0.projectDir)
            return path.standardizedFileURL.resolvingSymlinksInPath().path == location.path ||
                (try? path.checkResourceIsReachable()) == true &&
                (try? path.resourceValues(forKeys: [.fileResourceIdentifierKey]).fileResourceIdentifier)?
                    .isEqual(try? location.resourceValues(forKeys: [.fileResourceIdentifierKey]).fileResourceIdentifier) == true
        }) {
            select(existing)
            return
        }
        guard FileManager.default.fileExists(atPath: location.path) else {
            message = "Can’t find “\(url.lastPathComponent)”. If you moved it, choose Open Project to locate it."
            return
        }
        prepare { $0.openProject(at: location) }
    }

    func create(at url: URL, replacing replacement: ProjectReplacement? = nil, format: ProjectFormat = ProjectFormat()) {
        guard canLeave(active) else { return }
        // Replace in the owning tab so its outstanding autosave is flushed
        // before the existing package is moved aside.
        if let replacement, let owner = tabs.first(where: { replacement.matches(URL(fileURLWithPath: $0.projectDir)) }) {
            guard canLeave(owner) else { return }
            select(owner)
            owner.createProject(at: url, replacing: replacement, format: format)
            record(owner)
            return
        }
        prepare { $0.createProject(at: url, replacing: replacement, format: format) }
    }

    func importTimeline(_ format: String) {
        guard canLeave(active) else { return }
        prepare { $0.importInterchangePanel(format: format) }
    }

    func openDemo() {
        guard canLeave(active) else { return }
        if let existing = tabs.first(where: { $0.isDemo }) { select(existing) }
        else { prepare { $0.openDemo() } }
    }
}
