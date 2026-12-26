// Runs only against a uniquely identified, signed fixture.
import AppKit

let args = CommandLine.arguments
let bundle = URL(fileURLWithPath: args[1])
let id = args[2]
precondition(id.hasPrefix("com.mesh-talk.icon-test."))
let data = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
    .appendingPathComponent(id)
try FileManager.default.createDirectory(at: data, withIntermediateDirectories: false)
defer { try? FileManager.default.removeItem(at: data) }
let preference = data.appendingPathComponent("default-app-icon.json")
let center = DistributedNotificationCenter.default()
var drawn: String?
let token = center.addObserver(forName: Notification.Name(id + ".drawn"), object: nil, queue: .main) {
    drawn = $0.object as? String
}
defer { center.removeObserver(token) }

func save(_ preset: String) throws {
    try JSONEncoder().encode(preset).write(to: preference, options: .atomic)
}
func waitForDraw(_ preset: String, timeout: TimeInterval) throws {
    let start = ProcessInfo.processInfo.systemUptime
    while drawn != preset && ProcessInfo.processInfo.systemUptime - start < timeout {
        RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.005))
    }
    if drawn != preset { throw NSError(domain: "Dock host did not draw " + preset, code: 1) }
}
try save("aurora")
let open = Process()
open.executableURL = URL(fileURLWithPath: "/usr/bin/open")
open.arguments = ["-g", bundle.path]
try open.run()
open.waitUntilExit()
try waitForDraw("aurora", timeout: 25)
for preset in ["graphite", "classic", "glacier", "aurora", "sorbet", "pearl", "pine"] {
    drawn = nil
    let start = ProcessInfo.processInfo.systemUptime
    try save(preset)
    center.postNotificationName(Notification.Name(id + ".default-icon-changed"),
                                object: nil, userInfo: nil, deliverImmediately: true)
    try waitForDraw(preset, timeout: 3)
    print("\(preset) host redraw in \(Int((ProcessInfo.processInfo.systemUptime - start) * 1000)) ms")
}

let theme = data.appendingPathComponent("custom-app-icon-theme.json")
let artwork = try Data(contentsOf: URL(fileURLWithPath: args[3]))
try JSONEncoder().encode(["desktop": artwork.base64EncodedString()]).write(to: theme, options: .atomic)
func verifyRefresh(_ expected: String) throws {
    drawn = nil
    center.postNotificationName(Notification.Name(id + ".default-icon-changed"),
                                object: nil, userInfo: nil, deliverImmediately: true)
    try waitForDraw(expected, timeout: 3)
    print("host displayed " + expected)
}
try verifyRefresh("custom")
try save("glacier")
try verifyRefresh("custom")
try Data("{}".utf8).write(to: theme, options: .atomic)
try verifyRefresh("glacier")

// Explicit reapplication must redraw even when the saved preset is unchanged.
try verifyRefresh("glacier")

// A cleared theme takes precedence over artwork left by an older installation.
let legacy = data.appendingPathComponent("custom-app-icon.png")
try artwork.write(to: legacy, options: .atomic)
try FileManager.default.removeItem(at: theme)
try verifyRefresh("custom")
try Data("{}".utf8).write(to: theme, options: .atomic)
try verifyRefresh("glacier")
try FileManager.default.removeItem(at: theme)
try verifyRefresh("custom")
try Data(#"{"desktop":"invalid-base64!"}"#.utf8).write(to: theme, options: .atomic)
try verifyRefresh("glacier")
