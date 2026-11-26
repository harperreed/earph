// ABOUTME: Checks whether Foundation resolves a child process to the supplied private home.
// ABOUTME: Prints only the comparison result and never opens a player runtime.
import Foundation
let expected = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true).resolvingSymlinksInPath().path
let actual = FileManager.default.homeDirectoryForCurrentUser.resolvingSymlinksInPath().path
print(actual == expected ? "private home matched" : "home differs")
exit(actual == expected ? 0 : 1)
