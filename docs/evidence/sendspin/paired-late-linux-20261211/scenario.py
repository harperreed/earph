# ABOUTME: Drive two authenticated receivers through a late stream start and an on-time clear recovery.
# ABOUTME: Compare every captured nonzero stereo frame against its unique source position.
import struct


async def deliver(label, first, hold_b):
    count = 19200
    width = 1200
    signal = bytes(count * 4) if first is None else peer.pattern(first, count)
    target = clock() + 200000

    async def push(role):
        ahead = []
        for offset in range(0, count, width):
            timestamp = target + offset * 1000000 // 48000
            send_at = timestamp - 200000
            if role == "b" and hold_b:
                # Release the backlog in timestamp order, then resume normal pacing.
                send_at = max(send_at, target + 43000)
            await asyncio.sleep(max(0, send_at - clock()) / 1e6)
            packet = player.pack_player_audio_frame(timestamp, signal[offset * 4:(offset + width) * 4])
            issued = clock()
            player.stamp_send_ahead(packet, player.compute_send_ahead(timestamp, issued))
            await links[role][1].send_bytes(bytes(packet))
            ahead.append(timestamp - issued)
        return ahead

    timings = await asyncio.gather(*(push(role) for role in "ab"))
    await asyncio.sleep(max(0, target + 450000 - clock()) / 1e6)
    emit("delivery", phase=label, first=first, frames=count, chunk_frames=width,
         source_sha256=sha(signal), issued_ahead_us=dict(zip("ab", timings)))
    await snapshot(label)


def capture(role):
    data = (caps / f"{role}.pcm").read_bytes()
    # Compress consecutive source frames. Preserve both source and file offsets for independent reconstruction.
    spans = []
    for index, (left, right) in enumerate(struct.iter_unpack("<HH", data)):
        if (left, right) == (0, 0):
            continue
        source = left - 1
        if not (source >= 0 and right == (~source & 65535)):
            raise ValueError(f"unrecognized stereo frame in capture {role}, frame {index}")
        if spans and index == spans[-1][0] + spans[-1][2] and source == spans[-1][1] + spans[-1][2]:
            spans[-1][2] += 1
        else:
            spans.append([index, source, 1])
    emit("capture", role=role, frames=len(data) // 4, sha256=sha(data),
         spans=spans, exit_code=children[role].returncode)


async def run_late():
    peer.transport_peer.provenance_module.provenance()
    for model, digest in peer.MODEL_HASHES:
        assert sha(Path(model.__file__).read_bytes()) == digest
    app = web.Application()
    app.router.add_get("/sendspin", connection)
    runner = web.AppRunner(app, access_log=None)
    await runner.setup()
    site = web.TCPSite(runner, host, 0)
    await site.start()
    try:
        port = runner.addresses[0][1]
        await asyncio.gather(*(start(role, port) for role in "ab"))
        for _ in range(240):
            if len(links) == 2:
                status = await asyncio.gather(*(cli(role, "status", "--json") for role in "ab"))
                if all(not json.loads(value)["muted"] for value in status):
                    break
            if any(child.returncode is not None for child in children.values()):
                raise RuntimeError("receiver exited before becoming ready")
            await asyncio.sleep(0.05)
        else:
            raise TimeoutError("waiting for two activated, unmuted receivers")
        await snapshot("ready")
        for role in "ab":
            cmd = await asyncio.create_subprocess_exec(
                "/binp/earph-engine", "request", "--runtime", f"/tmp/{role}/rt",
                env=clients[role], stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE)
            req = {"schema_version": 1, "request_id": "build-receipt", "zone_id": "main",
                   "payload": {"method": "diagnostics.preview"}}
            body, _ = await asyncio.wait_for(cmd.communicate(json.dumps(req).encode() + bytes([10])), 4)
            report = json.loads(body)["receipt"]["result"]["value"]["report"]["bytes"]
            build = json.loads(report)["running_build"]["record"]
            emit("build", role=role, source_commit=build["commit"]["value"],
                 source_dirty=build["source_dirty"]["value"],
                 source_inputs_sha256=build["source_inputs_sha256"],
                 dependency_lock_sha256=build["dependency_lock_sha256"])
        emit("participants", authenticated=len(roles), distinct_owners=len(set(owner_ids.values())))
        await both("stream/start", {"server_transmitted": clock(), "player": {
            "codec": "pcm", "sample_rate": 48000, "channels": 2, "bit_depth": 16}})
        # The initial gain ramp consumes audio frames. Let it finish on scheduled silence.
        await deliver("warm_up", None, False)
        await both("stream/clear", {"server_transmitted": clock(), "roles": ["player"]})
        await deliver("late_start", 1000, True)
        await both("stream/clear", {"server_transmitted": clock(), "roles": ["player"]})
        await deliver("clear_recovery", 30000, False)
        await both("stream/end", {"roles": ["player"]})
        await asyncio.sleep(0.15)
        await snapshot("ended")
        await asyncio.gather(*(cli(role, "stop") for role in "ab"))
        await asyncio.gather(*(asyncio.wait_for(child.wait(), 8) for child in children.values()))
        for role in "ab":
            capture(role)
    finally:
        for role, child in children.items():
            if child.returncode is None:
                try:
                    await cli(role, "stop")
                    await asyncio.wait_for(child.wait(), 3)
                except (ValueError, OSError, TimeoutError):
                    if child.returncode is None:
                        child.kill()
                        await child.wait()
        await runner.cleanup()


asyncio.run(run_late())
