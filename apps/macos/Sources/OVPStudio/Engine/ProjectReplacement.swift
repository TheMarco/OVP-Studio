import AppKit
import Darwin

/// The save panel validates its final URL after the native Replace prompt.
/// Only an existing package at that point may take the replacement path.
@MainActor
final class NewProjectDestination: NSObject, NSOpenSavePanelDelegate {
    private(set) var replacement: ProjectReplacement?
    let format = ProjectFormatDraft()

    func panel(_ sender: Any, validate url: URL) throws {
        replacement = nil
        guard format.value.valid else {
            throw NSError(domain: "OVPStudio", code: 2, userInfo: [NSLocalizedDescriptionKey: ProjectFormat.invalidMessage])
        }
        replacement = try ProjectReplacement(existingAt: url)
    }
}

struct ProjectReplacement {
    private struct Identity: Equatable {
        let device: dev_t
        let inode: ino_t
        let birth: Int

        init?(_ url: URL) throws {
            var info = stat()
            if lstat(url.path, &info) != 0 {
                if errno == ENOENT { return nil }
                throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
            }
            guard info.st_mode & S_IFMT == S_IFDIR else { throw invalidPackage }
            device = info.st_dev
            inode = info.st_ino
            birth = info.st_birthtimespec.tv_sec
        }
    }

    private static let invalidPackage = NSError(domain: "OVPStudio", code: 1, userInfo: [
        NSLocalizedDescriptionKey: "This name belongs to a file, link or folder that isn’t an OVP project. Choose a different name."
    ])
    private let original: Identity
    private let destination: URL
    private struct Header: Decodable { let format: String }

    init?(existingAt url: URL) throws {
        guard let identity = try Identity(url) else { return nil }
        let file = url.appendingPathComponent("project.json")
        var info = stat()
        guard url.pathExtension.lowercased() == "ovp",
              lstat(file.path, &info) == 0, info.st_mode & S_IFMT == S_IFREG,
              let header = try? JSONDecoder().decode(Header.self, from: Data(contentsOf: file, options: .mappedIfSafe)),
              header.format == "ovp" else { throw Self.invalidPackage }
        original = identity
        destination = url
    }

    func matches(_ url: URL) -> Bool {
        (try? Identity(url)) == original
    }

    /// Prepare the whole blank project first. The two packages exchange names
    /// atomically on the same volume. The old package is never deleted.
    func replace<T>(at url: URL, prepare: (URL) throws -> Void, open: (URL) throws -> T) throws -> (T, URL) {
        let changed = StudioError(message: "The project changed while you were creating it. Choose New Project again.")
        guard url.path == destination.path, matches(url) else { throw changed }
        let parent = url.deletingLastPathComponent()
        let name = url.deletingPathExtension().lastPathComponent
        var backup = parent.appendingPathComponent("\(name) (Previous).ovp", isDirectory: true)
        var number = 2
        while FileManager.default.fileExists(atPath: backup.path) {
            backup = parent.appendingPathComponent("\(name) (Previous \(number)).ovp", isDirectory: true)
            number += 1
        }
        // The engine creates this path exclusively, including if another file
        // appears after the check above.
        try prepare(backup)
        guard let fresh = try Identity(backup) else { throw changed }
        var swapped = false
        do {
            guard matches(url), try Identity(backup) == fresh else { throw changed }
            guard renamex_np(url.path, backup.path, UInt32(RENAME_SWAP)) == 0 else {
                throw StudioError(message: "Studio couldn’t safely replace this project on this drive. Choose another name.")
            }
            swapped = true
            guard matches(backup), try Identity(url) == fresh else { throw changed }
            return (try open(url), backup)
        } catch {
            if swapped {
                guard matches(backup), try Identity(url) == fresh,
                      renamex_np(url.path, backup.path, UInt32(RENAME_SWAP)) == 0 else {
                    throw StudioError(message: "Studio couldn’t undo the replacement. Check both \(url.lastPathComponent) and \(backup.lastPathComponent) before continuing.")
                }
            }
            // Only the newly created, unused package may be discarded.
            if (try? Identity(backup)) == fresh { try? FileManager.default.removeItem(at: backup) }
            throw error
        }
    }
}
