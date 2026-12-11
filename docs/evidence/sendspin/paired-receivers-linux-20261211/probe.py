# ABOUTME: Send timestamp-identical PCM to two authenticated players across a clear and per-link jitter.
# ABOUTME: Check captured samples against the source, and report receiver timing and capture offsets.
import asyncio
import hashlib
import importlib.util
import json
import os
from pathlib import Path

from aiohttp import WSMsgType, web
from aiosendspin.models import core, player
from aiosendspin.noise import driver, keys, trust_store


def emit(event, **values):
    print(json.dumps({"event": event, **values}, separators=(",", ":")), flush=True)


def sha(data):
    return hashlib.sha256(data).hexdigest()


spec = importlib.util.spec_from_file_location(
    "server", "/repo/crates/earph-engine/tests/support/sendspin_player_server.py"
)
peer = importlib.util.module_from_spec(spec)
spec.loader.exec_module(peer)
clock = peer.now_us
origin_us = clock()
owner_ids = {}
root = Path("/tmp")
caps = Path("/captures")
host = "10.33.7.9"
roles = {}
links = {}
clients = {}
seen = {}
states = {}
expected = {}
children = {}
identity = keys.Identity.generate()


async def connection(request):
    assert request.remote == host
    ws = web.WebSocketResponse(compress=False, max_msg_size=100000)
    await ws.prepare(request)

    async def provider(client_id):
        _, psk = roles[client_id]
        return trust_store.ResolvedPsk(
            psk_id=keys.psk_id_for(psk),
            psk=psk,
            category=trust_store.PskCategory.LONG_TERM,
            counterparty_id=client_id,
        )

    try:
        res = await driver.run_handshake_server(
            ws, local_identity=identity, psk_provider=provider, timeout_s=5, strict=True
        )
        assert not res.noncompliance and not res.credential_mismatch
        role = roles[res.peer_id][0]

        async def send(kind, data):
            await enc.send_str(json.dumps({"type": kind, "payload": data}))

        enc = res.encrypted_ws
        await send("server/hello", {"name": "Paired digital capture"})
        hello = core.ClientHelloMessage.from_json((await enc.receive()).data).payload
        assert "player@v1" in hello.supported_roles
        enc = peer.transport_peer.ClockRespondingSocket(enc)
        await send(
            "server/activate",
            {"activities": ["playback"], "active_roles": ["player@v1"]},
        )
        seen[role] = 0
        while True:
            msg = await enc.receive()
            if msg.type != WSMsgType.TEXT:
                break
            doc = json.loads(msg.data)
            if doc["type"] == "client/state" and doc["payload"].get("available"):
                links[role] = (send, enc)
                seen[role] += 1
            if doc["type"] == "client/goodbye":
                break
    except Exception as exc:
        emit("server-error", reason=type(exc).__name__)
        raise
    return ws


async def cli(role, *args):
    p = await asyncio.create_subprocess_exec(
        "/binp/earph",
        "--runtime",
        f"/tmp/{role}/rt",
        *args,
        env=clients[role],
        stdout=asyncio.subprocess.PIPE,
        stderr=asyncio.subprocess.PIPE,
    )
    out, err = await asyncio.wait_for(p.communicate(), 6)
    if p.returncode:
        raise ValueError(str((role, args, p.returncode, err.decode()[:400])))
    return out


async def snapshot(label):
    async def read(role):
        st = json.loads(await cli(role, "status", "--json"))
        pb = st.get("sendspin_playback") or {}
        tim = pb.get("timing") or {}
        owner_ids[role] = st["owner_id"]
        fields = (
            "qualification",
            "anchored",
            "anchors",
            "backend_delay_basis",
            "correction",
            "dropped_frames",
            "underruns",
            "resyncs",
            "late_chunks",
            "idle_silence_frames",
            "inserted_silence_frames",
            "max_abs_error_us",
        )
        rec = {
            "source": st["source"],
            "transport": st["transport"],
            "muted": st["muted"],
            "phase": pb.get("phase"),
            "reconnects": pb.get("reconnects"),
            "submitted": pb.get("submitted_frames"),
            "timing": {field: tim[field] for field in fields},
        }
        states.setdefault(label, {})[role] = rec
        return rec

    values = await asyncio.gather(*(read(r) for r in "ab"))
    emit("state", stage=label, a=values[0], b=values[1])


async def start(role, port):
    rt = root / role
    rt.mkdir(mode=0o700)
    store = rt / "store"
    store.mkdir(mode=0o700)
    config = rt / "alsa.conf"
    endpoint = f"paired_{role}"
    config.write_text(
        f'pcm.null {{ type null }}\npcm.{endpoint} {{ type file slave.pcm null file "/captures/{role}.pcm" format raw }}\n'
    )
    client = keys.Identity.generate()
    psk = keys.generate_psk()
    roles[client.peer_id] = role, psk
    pub = list(identity.public_bytes)
    doc = {
        "schema_version": 1,
        "static_private": list(client.private_bytes),
        "pairing_psk": list(keys.generate_psk()),
        "catalog": {
            "capacity": 5,
            "records": [{"server_public": pub, "psk": list(psk), "last_used_order": 1}],
            "superseded_ids": [],
        },
        "last_playback_server": pub,
    }
    (store / "owner-document").write_text(json.dumps(list(json.dumps(doc).encode())))
    env = dict(
        os.environ, HOME=str(rt), XDG_RUNTIME_DIR=str(rt), ALSA_CONFIG_PATH=str(config)
    )
    clients[role] = env
    p = await asyncio.create_subprocess_exec(
        "/binp/earph",
        "--runtime",
        str(rt / "rt"),
        "sendspin",
        "--server",
        f"ws://{host}:{port}/sendspin",
        "--server-key",
        identity.peer_id,
        "--output",
        endpoint,
        "--volume",
        "0",
        "--period",
        "480",
        "--buffer",
        "1920",
        "--credential-helper",
        "/binp/fixture-helper",
        "--credential-store",
        f"fixture:owner:{store}",
        "--credential-lock",
        str(store / "owner.lock"),
        env=env,
        stdout=asyncio.subprocess.DEVNULL,
        stderr=asyncio.subprocess.DEVNULL,
    )
    children[role] = p


async def both(kind, data):
    await asyncio.gather(*(links[r][0](kind, data) for r in "ab"))


async def segment(tag, first_frame):
    offsets = {}
    signal = peer.pattern(first_frame, 24000)
    expected[tag] = signal
    pcm = bytes(4800 * 4) + signal
    target = clock() + 300000

    async def push(role):
        issue = []
        for step, offset in enumerate(range(0, len(pcm) // 4, 1200)):
            jitter = 12000 if role == "b" and step % 4 == 2 else 0
            scheduled = target + step * 25000
            await asyncio.sleep(max(0, (scheduled - 300000 + jitter - clock()) / 1e6))
            issued = clock()
            packet = player.pack_player_audio_frame(
                scheduled, pcm[offset * 4 : (offset + 1200) * 4]
            )
            player.stamp_send_ahead(
                packet, player.compute_send_ahead(scheduled, issued)
            )
            await links[role][1].send_bytes(bytes(packet))
            issue.append(issued - (scheduled - 300000))
        offsets[role] = issue

    async def during():
        await asyncio.sleep(0.35)
        await snapshot(tag + "_during")

    await asyncio.gather(push("a"), push("b"), during())
    await asyncio.sleep(max(0, (target + 610000 - clock()) / 1e6))
    emit(
        "segment",
        tag=tag,
        common_target_from_probe_start_us=target - origin_us,
        source_sha256=sha(signal),
        frames=len(signal) // 4,
        per_chunk_extra_send_delay_us=offsets,
    )
    await snapshot(tag)


async def run():
    peer.transport_peer.provenance_module.provenance()
    for mod, digest in peer.MODEL_HASHES:
        assert sha(Path(mod.__file__).read_bytes()) == digest
    app = web.Application()
    app.router.add_get("/sendspin", connection)
    runner = web.AppRunner(app, access_log=None)
    await runner.setup()
    site = web.TCPSite(runner, host, 0)
    await site.start()
    port = runner.addresses[0][1]
    try:
        await asyncio.gather(*(start(r, port) for r in "ab"))
        for _ in range(240):
            if len(links) == 2:
                break
            for r, p in children.items():
                if p.returncode is not None:
                    raise RuntimeError(
                        f"Receiver {r} exited with status {p.returncode}"
                    )
            await asyncio.sleep(0.05)
        assert set(links) == set("ab"), ("available", seen)
        await snapshot("ready")
        assert len(set(owner_ids.values())) == 2
        for role in "ab":
            cmd = await asyncio.create_subprocess_exec(
                "/binp/earph-engine",
                "request",
                "--runtime",
                f"/tmp/{role}/rt",
                env=clients[role],
                stdin=asyncio.subprocess.PIPE,
                stdout=asyncio.subprocess.PIPE,
                stderr=asyncio.subprocess.PIPE,
            )
            req = {
                "schema_version": 1,
                "request_id": "build-receipt",
                "zone_id": "main",
                "payload": {"method": "diagnostics.preview"},
            }
            body, _ = await asyncio.wait_for(
                cmd.communicate(json.dumps(req).encode() + bytes([10])), 4
            )
            record = json.loads(
                json.loads(body)["receipt"]["result"]["value"]["report"]["bytes"]
            )["running_build"]["record"]
            emit(
                "running_build",
                role=role,
                source_commit=record["commit"]["value"],
                source_dirty=record["source_dirty"]["value"],
                source_inputs_sha256=record["source_inputs_sha256"],
                dependency_lock_sha256=record["dependency_lock_sha256"],
            )
        # The CLI's two unmute commands can follow the initial client/state slightly.
        for _ in range(50):
            pair = await asyncio.gather(*(cli(r, "status", "--json") for r in "ab"))
            if all(not json.loads(v)["muted"] for v in pair):
                break
            await asyncio.sleep(0.03)
        else:
            raise AssertionError("unmute")
        await both(
            "stream/start",
            {
                "server_transmitted": clock(),
                "player": {
                    "codec": "pcm",
                    "sample_rate": 48000,
                    "channels": 2,
                    "bit_depth": 16,
                },
            },
        )
        await segment("before_clear", 1000)
        await both("stream/clear", {"server_transmitted": clock(), "roles": ["player"]})
        await segment("after_clear", 30000)
        await both("stream/end", {"roles": ["player"]})
        await asyncio.sleep(0.15)
        await snapshot("ended")
        await asyncio.gather(*(cli(r, "stop") for r in "ab"))
        await asyncio.gather(
            *(asyncio.wait_for(p.wait(), 8) for p in children.values())
        )
        obs = {}
        for role in "ab":
            data = (caps / f"{role}.pcm").read_bytes()
            assert len(data) % 4 == 0
            marks = {}
            for tag, sig in expected.items():
                index = data.find(sig)
                assert index < 0 or index % 4 == 0
                marks[tag] = {
                    "frame": index // 4 if index >= 0 else None,
                    "matches": data.count(sig),
                    "sha256": sha(data[index : index + len(sig)])
                    if index >= 0
                    else None,
                }
            reconstructed = bytearray(len(data))
            for tag, mark in marks.items():
                if mark["frame"] is not None:
                    index = mark["frame"] * 4
                    reconstructed[index : index + len(expected[tag])] = expected[tag]
            obs[role] = {
                "entire_capture_reconstructed": (bytes(reconstructed) == data),
                "capture_frames": len(data) // 4,
                "capture_sha256": sha(data),
                "markers": marks,
                "cli_exit": children[role].returncode,
            }
        emit("captures", **obs)
        diffs = {
            tag: obs["b"]["markers"][tag]["frame"] - obs["a"]["markers"][tag]["frame"]
            for tag in expected
        }
        emit(
            "result",
            passed=True,
            distinct_authenticated_clients=len(roles),
            distinct_owners=len(set(owner_ids.values())),
            available=seen,
            b_minus_a_file_frame_index=diffs,
            after_minus_before_index_difference_frames=diffs["after_clear"]
            - diffs["before_clear"],
        )
    finally:
        for role, p in children.items():
            if p.returncode is None:
                try:
                    await cli(role, "stop")
                except (ValueError, OSError, TimeoutError) as error:
                    emit("stop-failed", role=role, reason=type(error).__name__)
                try:
                    await asyncio.wait_for(p.wait(), 2)
                except TimeoutError:
                    p.kill()
                    await p.wait()
        await runner.cleanup()


asyncio.run(run())
