# ABOUTME: Drives the pinned aiosendspin server's actual CPace exchange through private process pipes.
# ABOUTME: Verifies both sealed fields and returns only a digest of the synthetic pairing key.
import asyncio
import base64
import hashlib
import importlib.metadata
import json
import signal

from aiohttp import WSMessage, WSMsgType
from aiosendspin.noise import pairing, pairing_code
from aiosendspin.noise.session import NoiseCipherSuite
from pairing_peer import provenance, receive, send


def decode(text):
    return base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))


class Pipe:
    async def send_str(self, message):
        send(json.loads(message))

    async def receive(self):
        return WSMessage(WSMsgType.TEXT, json.dumps(receive()), "")


async def main():
    provenance()
    assert importlib.metadata.version("cpace") == "0.1.0"
    nonce_a = pairing_code.generate_nonce()
    request = receive()
    handshake = bytes(request.get("handshake", range(32)))
    index = request.get("index", 3)
    assert len(handshake) == 32 and 0 < index <= 0xFFFFFFFF
    send({"nonce_a": list(nonce_a)})
    digits = receive()["digits"]
    entered = digits if request["correct"] else str((int(digits) + 1) % 1_000_000).zfill(6)
    sid = pairing._pake_sid(handshake, index, 1)
    server = await pairing._run_server_pake(Pipe(), entered.encode(), sid, on_noncompliance=None)
    reply = receive()
    if not request["correct"] or request.get("cancelled", False):
        assert reply == {"aborted": True}
        return
    assert server.verify(decode(reply["client_kc"]))
    suite = NoiseCipherSuite.CHACHAPOLY

    def open_field(label, value):
        key = pairing._wrap_key(label, sid, server)
        return pairing._wrap_aead(suite, key).decrypt(pairing._WRAP_NONCE, decode(value), None)

    nonce_b = open_field(pairing._NONCE_WRAP_LABEL, reply["wrapped_nonce"])
    assert pairing_code.verify_commit(nonce_b, bytes(request["commitment"]))
    assert pairing_code.derive_digits(handshake, nonce_a, nonce_b) == entered
    psk = open_field(pairing._PSK_WRAP_LABEL, reply["wrapped_psk"])
    send({"psk_digest": list(hashlib.sha256(psk).digest())})


if __name__ == "__main__":
    signal.alarm(30)
    asyncio.run(main())
