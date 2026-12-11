#!/usr/bin/env python3
# ABOUTME: Pairs through the real HTTPS controls using a disposable Linux keyring and protocol peer.
# ABOUTME: Restarts the room and keyring, then verifies the same authenticated player rejoins.
"""Run with the pinned scripts/sendspin-loopback Python environment and built native binaries."""

import argparse
import asyncio
import importlib.util
import json
import os
import secrets
import signal
import subprocess
import sys
import tempfile
from contextlib import contextmanager, suppress
from pathlib import Path

from aiohttp import ClientSession, CookieJar, WSMsgType, web
from aiosendspin.models.types import PairingCodeFormat
from aiosendspin.noise import driver, keys, pairing, trust_store

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location(
    "transport_peer", ROOT / "crates/earph-network/tests/support/sendspin_peer.py"
)
PEER = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(PEER)


async def exercise(host, bins, directory, socket_dir):
    assert bins.is_absolute()
    PEER.provenance_module.provenance()
    credentials = directory / "credentials"
    credentials.mkdir()
    (credentials / "keyring").write_text(secrets.token_hex(32))
    env = dict(
        os.environ,
        HOME=str(directory),
        XDG_DATA_HOME=str(directory / "data"),
        XDG_CONFIG_HOME=str(directory / "config"),
        XDG_CACHE_HOME=str(directory / "cache"),
        XDG_RUNTIME_DIR=str(socket_dir / "run"),
        CREDENTIALS_DIRECTORY=str(credentials),
        EARPH_BIN=str(bins / "earph"),
        EARPH_ENGINE=str(bins / "earph-engine"),
        ALSA_CONFIG_PATH=str(directory / "alsa.conf"),
    )
    env.pop("GNOME_KEYRING_CONTROL", None)
    env.pop("DBUS_SESSION_BUS_ADDRESS", None)
    env.pop("DISPLAY", None)
    Path(env["XDG_RUNTIME_DIR"]).mkdir(mode=0o700)
    Path(env["ALSA_CONFIG_PATH"]).write_text(
        "ctl.hw { @args [ CARD ] @args.CARD { type string } type hw card $CARD }\n"
        'pcm.room_fixture { type null hint { show on description "Private fixture" } }\n'
    )
    state = socket_dir / "room"

    @contextmanager
    def block_settings_save():
        settings_file = state / "room.json"
        saved_file = state / "room.json.saved"
        settings_file.rename(saved_file)
        try:
            settings_file.mkdir()
            yield
        finally:
            if settings_file.is_dir():
                settings_file.rmdir()
            saved_file.rename(settings_file)

    identity = keys.Identity.generate()
    store = trust_store.InMemoryServerPairingStore()
    pairing_code = asyncio.Future()
    admitted = []
    sockets = []
    peer_failed = asyncio.Future()
    receiver = None

    async def connection(request):
        if request.remote != host:
            raise web.HTTPForbidden()
        ws = web.WebSocketResponse(compress=False, max_msg_size=100000)
        await ws.prepare(request)
        try:

            async def public_record(client_id):
                record = await store.record_by_client_id(client_id)
                if record is None:
                    return trust_store.ResolvedPsk(
                        keys.psk_id_for(driver.SENTINEL_PSK),
                        driver.SENTINEL_PSK,
                        trust_store.PskCategory.SENTINEL,
                    )
                return trust_store.ResolvedPsk(
                    psk=record.psk,
                    psk_id=keys.psk_id_for(record.psk),
                    category=trust_store.PskCategory.LONG_TERM,
                    counterparty_id=client_id,
                )

            result = await driver.run_handshake_server(
                ws, local_identity=identity, psk_provider=public_record, timeout_s=8, strict=True
            )
            enc = result.encrypted_ws

            async def send(kind, payload):
                await enc.send_str(json.dumps({"type": kind, "payload": payload}))

            await send("server/hello", {"name": "Private room fixture"})
            hello = json.loads((await enc.receive()).data)["payload"]
            assert hello["name"] == "Control Room", "server received the wrong public room name"
            enc = PEER.ClockRespondingSocket(enc)
            if not await store.record_by_client_id(result.peer_id):
                await send(
                    "server/activate",
                    {
                        "activities": ["pairing"],
                        "active_roles": [],
                        "pairing": {"method": "dynamic_pairing_code", "format": "digits"},
                    },
                )

                async def entered_code():
                    return await asyncio.shield(pairing_code)

                await pairing.run_dynamic_pairing_code_server(
                    enc,
                    pairing_index=1,
                    handshake_hash=result.handshake_hash,
                    pairing_code_provider=entered_code,
                    pairing_format=PairingCodeFormat.DIGITS,
                    client_id=result.peer_id,
                    store=store,
                )
                enc.suppress_times = True
                await driver.run_rehandshake_server(
                    enc,
                    local_identity=identity,
                    client_id=result.peer_id,
                    suite=result.suite,
                    prologue=result.handshake_hash,
                    psk=await public_record(result.peer_id),
                    timeout_s=5,
                    strict=True,
                )
                enc.suppress_times = False
                await send("server/activate", {"activities": [], "active_roles": []})
                assert json.loads((await enc.receive()).data)["type"] == "client/goodbye"
            else:
                assert "player@v1" in hello["supported_roles"]
                assert "controller@v1" not in hello["supported_roles"]
                await send("server/activate", {"activities": ["playback"], "active_roles": ["player@v1"]})
                admitted.append(result.peer_id)
                sockets.append(ws)
                while True:
                    message = await enc.receive()
                    if message.type != WSMsgType.TEXT or json.loads(message.data)["type"] == "client/goodbye":
                        break
        except Exception as error:
            if not peer_failed.done():
                peer_failed.set_result(error)
            raise
        return ws

    peer = web.Application()
    peer.router.add_get("/sendspin", connection)
    runner = web.AppRunner(peer, access_log=None)
    await runner.setup()
    site = web.TCPSite(runner, host, 0)
    await site.start()
    port = runner.addresses[0][1]
    address = f"{host}:{port}"

    async def stop():
        if receiver is None or receiver.returncode is not None:
            return
        try:
            # Startup can fail before the room publishes its PID.
            with suppress(FileNotFoundError, ProcessLookupError):
                pid = int((directory / "pid").read_text())
                os.kill(pid, signal.SIGTERM)
                await asyncio.wait_for(receiver.wait(), 22)
        finally:
            if receiver.returncode is None:
                with suppress(ProcessLookupError):
                    receiver.kill()
                await asyncio.wait_for(receiver.wait(), 5)

    try:
        for boot in range(2):
            if boot:
                await site.stop()
            (directory / "pid").unlink(missing_ok=True)
            receiver = await asyncio.create_subprocess_exec(
                "dbus-run-session",
                "--",
                str(ROOT / "appliance/debian/start-session"),
                "sh",
                "-c",
                'echo "$$" > "$HOME/pid"; exec "$@"',
                "sh",
                str(bins / "earph-room"),
                "serve",
                "-state",
                str(state),
                "-listen",
                "127.0.0.1:0",
                env=env,
                stdout=asyncio.subprocess.DEVNULL,
                stderr=asyncio.subprocess.PIPE,
            )
            async with asyncio.timeout(25):
                while True:
                    line = await receiver.stderr.readline()
                    if not line:
                        raise RuntimeError("room service exited before listening")
                    if b"Earph Room listening on " in line:
                        url = "https://" + line.decode().strip().split()[-1]
                        break
            async with ClientSession(cookie_jar=CookieJar(unsafe=True), headers={"Origin": url}) as browser:

                async def post(action, base=url, **data):
                    async with browser.post(base + "/api/" + action, json=data, ssl=False) as response:
                        if response.status != 200:
                            raise RuntimeError(f"room {action} returned {response.status}")

                await post("login", key=(state / "access.key").read_text())
                if boot == 0:
                    await post("join", Name="Control Room", Server=address, Output="room_fixture")
                if boot:
                    # The receiver boots before the server listens. It must recover without a click.
                    async with asyncio.timeout(20):
                        while True:
                            async with browser.get(url + "/api/room", ssl=False) as response:
                                status = (await response.json())["player"]
                            if status["phase"] == "error":
                                raise RuntimeError(status["message"])
                            if status["phase"] == "retrying":
                                break
                            await asyncio.sleep(0.05)
                    site = web.TCPSite(runner, host, port)
                    await site.start()
                async with asyncio.timeout(45):
                    while True:
                        if peer_failed.done():
                            raise peer_failed.result()
                        async with browser.get(url + "/api/room", ssl=False) as response:
                            player = (await response.json())["player"]
                        if player["phase"] == "error":
                            raise RuntimeError(player["message"])
                        if player.get("code") and not pairing_code.done():
                            pairing_code.set_result(player["code"])
                        if player["phase"] == "connected" and len(admitted) == 1 + boot * 3:
                            break
                        await asyncio.sleep(0.05)

                async def expect_controls(muted, gain):
                    status = await asyncio.create_subprocess_exec(
                        str(bins / "earph"),
                        "--runtime",
                        str(state / "engine"),
                        "status",
                        "--json",
                        stdout=asyncio.subprocess.PIPE,
                    )
                    data, _ = await status.communicate()
                    assert status.returncode == 0
                    observed = json.loads(data)
                    assert (observed["muted"], observed["listener_muted"]) == (muted, muted)
                    assert observed["software_gain_db"] == gain, observed["software_gain_db"]

                await expect_controls(boot == 1, -40)
                if boot == 0:
                    with block_settings_save():
                        for action, body in [("volume", {"db": -55}), ("mute", {"muted": True})]:
                            async with browser.post(url + "/api/" + action, json=body, ssl=False) as response:
                                detail = (await response.json()).get("error", "")
                                assert response.status == 503 and "applied" in detail and "restart" in detail
                        await expect_controls(True, -55)
                        await sockets[-1].close(code=1001)
                        async with asyncio.timeout(25):
                            while len(admitted) != 2:
                                if peer_failed.done():
                                    raise peer_failed.result()
                                await asyncio.sleep(0.05)
                        await expect_controls(True, -55)
                        # Retry the same room without asking to change its gain or mute.
                        await post("join", Name="Control Room", Server=address, Output="room_fixture")
                        async with asyncio.timeout(25):
                            while len(admitted) != 3:
                                if peer_failed.done():
                                    raise peer_failed.result()
                                await asyncio.sleep(0.05)
                        await expect_controls(True, -55)
                    await post("mute", muted=True)
                else:
                    with block_settings_save():
                        changed = {"Name": "Changed room", "Server": address, "Output": "room_fixture"}
                        async with browser.post(url + "/api/join", json=changed, ssl=False) as response:
                            assert response.status == 503, response.status
                        async with browser.get(url + "/api/room", ssl=False) as response:
                            view = await response.json()
                            assert view["player"]["phase"] == "idle"
                            assert view["settings"]["player"]["name"] == "Control Room"
                        original = {"Name": "Control Room", "Server": address, "Output": "room_fixture"}
                        async with browser.post(url + "/api/join", json=original, ssl=False) as response:
                            assert response.status == 503, "a stopped room must confirm its settings"
                        async with browser.get(url + "/api/room", ssl=False) as response:
                            assert (await response.json())["player"]["phase"] == "idle"
                    await post("join", **original)
                    async with asyncio.timeout(25):
                        while len(admitted) != 5:
                            if peer_failed.done():
                                raise peer_failed.result()
                            await asyncio.sleep(0.05)
                    await expect_controls(True, -40)
                    assert json.loads((state / "room.json").read_text())["player"]["name"] == "Control Room"
                await stop()
        assert pairing_code.done() and len(admitted) == 5 and len(set(admitted)) == 1
        print(
            "PASS: paired room kept applied gain and mute through reconnect and Join after save failures; a fresh room loaded the saved settings"
        )
    finally:
        try:
            await stop()
        finally:
            await runner.cleanup()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", required=True, help="this machine’s numeric non-loopback LAN address")
    parser.add_argument(
        "--bin", type=Path, required=True, help="directory with built earph-room, earph and credential helper"
    )
    args = parser.parse_args()
    os.umask(0o077)
    if subprocess.run([ROOT / "scripts/active_test_workspace.py"]).returncode:
        wrapper = ROOT / "scripts/test-workspace"
        os.execv(wrapper, [str(wrapper), "--", sys.executable, *sys.argv])
    # The supervisor reaps surviving session children before it removes these directories.
    directory = Path(tempfile.mkdtemp(prefix="er-", dir=os.environ["EARPH_TEST_WORK_ROOT"]))
    socket_dir = Path(tempfile.mkdtemp(prefix="r-", dir=os.environ["EARPH_TEST_SOCKET_ROOT"]))
    asyncio.run(asyncio.wait_for(exercise(args.host, args.bin.resolve(), directory, socket_dir), 240))
