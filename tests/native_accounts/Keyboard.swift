import Foundation

// Isolated AppKit tests use only these event fixtures. The Rust bridge tests
// cover the production layout mapping and physical-key fallback.
@_cdecl("waal_command_key")
func fixtureCommandKey(_ text: UnsafePointer<CChar>, _ code: UInt16) -> UInt8 {
    let key = String(cString: text).lowercased()
    if key.utf8.count == 1, let byte = key.utf8.first, (97...122).contains(byte) { return byte }
    switch key {
    case "+", "=": return UInt8(ascii: "+")
    case "-", "−": return UInt8(ascii: "-")
    case "0": return UInt8(ascii: "0")
    case ")" where code == 29: return UInt8(ascii: "0")
    case "?": return 0
    default:
        return [0: UInt8(ascii: "a"), 3: UInt8(ascii: "f"), 11: UInt8(ascii: "b"),
                13: UInt8(ascii: "w")][code] ?? 0
    }
}
