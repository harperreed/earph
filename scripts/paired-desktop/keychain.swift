// ABOUTME: Creates or unlocks one synthetic file keychain in the disposable qualification directory.
// ABOUTME: Disables prompts and leaves every login or system keychain alone.
import Foundation
import Security
let directory = URL(fileURLWithPath: CommandLine.arguments[1])
precondition(CommandLine.arguments[1].hasPrefix("/private/tmp/earph-paired-"))
let path = directory.appendingPathComponent("earph-fixture.keychain-db").path
let create = CommandLine.arguments.count == 2
var keychain: SecKeychain?
let password = FileHandle.standardInput.readDataToEndOfFile()
precondition(password.count == 32)
precondition(SecKeychainSetUserInteractionAllowed(false) == errSecSuccess)
if create {
    precondition(!FileManager.default.fileExists(atPath: path))
    let code = password.withUnsafeBytes { SecKeychainCreate(path, UInt32($0.count), $0.baseAddress, false, nil, &keychain) }
    guard code == errSecSuccess else { print("synthetic keychain creation status", code); exit(1) }
} else {
    precondition(CommandLine.arguments.count == 3 && CommandLine.arguments[2] == "unlock")
    precondition(SecKeychainOpen(path, &keychain) == errSecSuccess)
}
guard let keychain else { exit(1) }
let unlock = password.withUnsafeBytes { SecKeychainUnlock(keychain, UInt32($0.count), $0.baseAddress, true) }
guard unlock == errSecSuccess else { print("synthetic keychain unlock status", unlock); exit(1) }
