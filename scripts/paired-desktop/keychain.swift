// ABOUTME: Creates and unlocks one synthetic file keychain in the disposable qualification directory.
// ABOUTME: Disables prompts and leaves every login or system keychain alone.
import Foundation
import Security
let directory = URL(fileURLWithPath: CommandLine.arguments[1])
precondition(CommandLine.arguments[1].hasPrefix("/private/tmp/earph-paired-"))
let path = directory.appendingPathComponent("earph-fixture.keychain-db").path
precondition(!FileManager.default.fileExists(atPath:path))
var keychain: SecKeychain?
var bytes = [UInt8](repeating: 0, count: 32)
precondition(SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes) == errSecSuccess)
let password = Data(bytes).base64EncodedString()
let size = UInt32(password.utf8.count)
precondition(SecKeychainSetUserInteractionAllowed(false) == errSecSuccess)
let code = SecKeychainCreate(path,size,password,false,nil,&keychain)
guard code == errSecSuccess, let keychain else { print("synthetic keychain creation status", code); exit(1) }
let unlock = SecKeychainUnlock(keychain,size,password,true)
guard unlock == errSecSuccess else { print("synthetic keychain unlock status",unlock); exit(1) }
