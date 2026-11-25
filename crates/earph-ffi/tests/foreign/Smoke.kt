// ABOUTME: Sends real control frames through generated Kotlin bindings.
// ABOUTME: Exercises typed failures and releases clients without stopping their owner.
import java.nio.file.Files
import java.nio.file.Path
import com.sun.jna.Native
import uniffi.earph_ffi.ClientException
import uniffi.earph_ffi.LocalClient
import uniffi.earph_ffi.RequestCancellation
import uniffi.earph_ffi.bindingVersion

fun decodeHex(value: String): ByteArray = value.chunked(2).map { it.toInt(16).toByte() }.toByteArray()
fun encodeHex(value: ByteArray): String = value.joinToString("") { "%02x".format(it.toInt() and 255) }
fun failure(body: () -> Unit): String {
    try { body() } catch (error: ClientException.Engine) {
        check(error.detail.isNotEmpty())
        return error.code
    }
    error("expected a typed Core failure")
}
fun main(args: Array<String>) {
    check(args.size == 3 || (args.size == 5 && args[3] == "--cancel-after-apply"))
    check(Native.POINTER_SIZE > 0)
    check(Path.of(System.getProperty("jnidispatch.path")).toRealPath() == Path.of(args[2]).toRealPath())
    if (args.size == 5) {
        val command = Files.readAllBytes(Path.of(args[1]))
        LocalClient(args[4]).use { waiting ->
            RequestCancellation().use { token ->
                val signal = kotlin.concurrent.thread(isDaemon = true) {
                    if (readlnOrNull() == "cancel") token.cancel()
                }
                println("cancelled_wait\t!" + failure { waiting.requestCancellable(command, token) })
                signal.join()
            }
        }
        LocalClient(args[0]).use { client -> println("replay\t" + encodeHex(client.request(command))) }
        return
    }
    val commands = Files.readAllLines(Path.of(args[1])).map { it.split('\t', limit = 2) }
    check(commands.size > 1)
    println("private_dispatcher\tverified")
    println("binding_version\t" + bindingVersion())
    LocalClient(args[0]).use { client ->
        for (row in commands.dropLast(1)) println(row[0] + "\t" + encodeHex(client.request(decodeHex(row[1]))))
        println("preflight_empty\t!" + failure { client.request(byteArrayOf()) })
        println("preflight_oversized\t!" + failure { client.request(ByteArray(1_048_577)) })
    }
    LocalClient(args[0]).use { client ->
        val row = commands.last()
        val command = decodeHex(row[1])
        RequestCancellation().use { cancelled ->
            cancelled.cancel()
            cancelled.cancel()
            println("cancelled_wait\t!" + failure { client.requestCancellable(command, cancelled) })
        }
        RequestCancellation().use { token ->
            println(row[0] + "\t" + encodeHex(client.requestCancellable(command, token)))
        }
    }
    println("path_empty\t!" + failure { LocalClient("").use { } })
    println("path_oversized\t!" + failure { LocalClient("é".repeat(31)).use { } })
}
