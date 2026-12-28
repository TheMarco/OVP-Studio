import Foundation

/// Preserve ordinary wire IDs. For names with spaces or punctuation the two
/// editors use the same reversible ASCII spelling, portable in V5 history.
enum CutName {
    private static let prefix = "cut__"

    static func id(_ name: String) -> String {
        if !name.hasPrefix(prefix), name.range(of: "^[A-Za-z][A-Za-z0-9_-]*$", options: .regularExpression) != nil {
            return name
        }
        return prefix + name.utf8.map { byte -> String in
            switch byte {
            case 32: return "-"
            case 48...57, 65...90, 97...122: return String(UnicodeScalar(byte))
            default: return String(format: "_%02x", byte)
            }
        }.joined()
    }

    static func display(_ key: String) -> String {
        if key == "main" { return "Original Cut" }
        guard key.hasPrefix(prefix) else { return key }
        var bytes = key.utf8.dropFirst(prefix.count)
        var raw = [UInt8]()
        while let byte = bytes.popFirst() {
            if byte == 95 {
                guard bytes.count >= 2, let b = UInt8(String(decoding: bytes.prefix(2), as: UTF8.self), radix: 16) else { return key }
                bytes = bytes.dropFirst(2)
                raw.append(b)
            } else { raw.append(byte == 45 ? 32 : byte) }
        }
        guard let name = String(bytes: raw, encoding: .utf8), !name.isEmpty,
              !name.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains),
              id(name) == key else { return key }
        return name
    }

    static func problem(_ name: String, existing: [String]) -> String? {
        if name.isEmpty { return "Enter a cut name." }
        if id(name).utf8.count > 80 { return "Use a shorter name for this cut." }
        if name.lowercased() == "main" || existing.contains(where: { display($0).lowercased() == name.lowercased() }) {
            return "This project already has a cut with that name."
        }
        return nil
    }
}
