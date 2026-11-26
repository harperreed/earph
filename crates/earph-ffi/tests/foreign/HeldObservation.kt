// ABOUTME: Holds a real events.get reply until the private playback observer releases it.
// ABOUTME: Returns the original bytes and closes the generated SDK handle before reporting release.
import com.sun.jna.Native
import java.nio.file.Path
import java.security.MessageDigest
import java.util.Base64
import uniffi.earph_ffi.LocalClient
import uniffi.earph_ffi.bindingVersion

fun main(args: Array<String>) {
    require(args.size == 2)
    check(Native.POINTER_SIZE > 0)
    check(Path.of(System.getProperty("jnidispatch.path")).toRealPath() == Path.of(args[1]).toRealPath())
    LocalClient(args[0]).use { client ->
        println("ready " + bindingVersion())
        val reply = client.request(readln().toByteArray(Charsets.UTF_8))
        val digest = MessageDigest.getInstance("SHA-256").digest(reply)
        println("held " + java.util.HexFormat.of().formatHex(digest))
        check(readln() == "release")
        println("reply " + Base64.getEncoder().encodeToString(reply))
    }
    println("released")
}
