// ABOUTME: Requests a normal AppKit quit for one test-owned extracted application.
// ABOUTME: Verifies the exact executable and bundle paths before addressing its PID.
import AppKit
import Foundation
guard CommandLine.arguments.count == 3, let pid = Int32(CommandLine.arguments[1]) else { exit(2) }
let expected = URL(fileURLWithPath: CommandLine.arguments[2]).resolvingSymlinksInPath().standardizedFileURL
let executable = expected.appendingPathComponent("Contents/MacOS/earph-desktop").standardizedFileURL
guard let app = NSRunningApplication(processIdentifier: pid),
      app.executableURL?.resolvingSymlinksInPath().standardizedFileURL.path == executable.path,
      app.bundleURL?.resolvingSymlinksInPath().standardizedFileURL.path == expected.path,
      !app.isTerminated else { exit(3) }
guard app.terminate() else { exit(4) }
print("sent normal Quit to verified private bundle")
