# ABOUTME: Supplies paced silent PCM to the active Linux queue visibility trial.
# ABOUTME: Fences the test to a private ALSA FIFO and checks live progress after every edit.
import os
import wave
from pathlib import Path
from threading import Event, Thread


class ActivePlayback:
    endpoint = "queue_visibility_fifo"
    session = "q"
    config = Path("/tmp/visible-queue-alsa.conf")
    fifo = Path("/tmp/visible-queue.pcm")
    fixture = Path("/tmp/visible-queue.wav")

    def __init__(self, request, send, wait_for):
        self.request = request
        self.send = send
        self.wait_for = wait_for
        self.sequence = 0
        self.bytes = 0
        self.error = None
        self.stop = Event()

    def __enter__(self):
        assert os.getenv("DISPLAY") == ":73" and os.getenv("HOME") == "/tmp/home"
        assert not Path("/dev/snd").exists() and not Path("/sys/class/sound").exists()
        assert os.getenv("ALSA_CONFIG_PATH") == str(self.config)
        os.mkfifo(self.fifo, 0o600)
        self.config.write_text(f'pcm.null {{ type null }}\npcm.{self.endpoint} '
                               f'{{ type file slave.pcm null file "{self.fifo}" format raw }}\n')
        with wave.open(str(self.fixture), "wb") as wav:
            wav.setparams((2, 2, 48000, 0, "NONE", "not compressed"))
            silence = bytes(48000 * 4)
            for _ in range(180):
                wav.writeframesraw(silence)
        self.fd = os.open(self.fifo, os.O_RDONLY | os.O_NONBLOCK | os.O_CLOEXEC)
        self.thread = Thread(target=self.drain, daemon=True)
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.stop.set()
        self.thread.join(2)
        assert not self.thread.is_alive()
        os.close(self.fd)
        assert self.error is None, self.error

    def drain(self):
        # At most 480 stereo signed16 frames per 10 ms. Never catch up in a burst.
        try:
            while not self.stop.wait(.010):
                try:
                    data = os.read(self.fd, 480 * 4)
                except BlockingIOError:
                    continue
                assert not any(data), "non-silent PCM reached private FIFO"
                self.bytes += len(data)
        except Exception as exc:
            self.error = exc

    def sid(self):
        self.sequence += 1
        return f"active-render-{self.sequence}"

    def state(self):
        return self.send(self.request("state.get", self.sid()))["result"]["value"]

    def command(self, method, expected=("applied",), session=None, **fields):
        basis = self.state()
        envelope = self.request(method, self.sid(), basis, **fields)
        envelope["session_id"] = session if session is not None else basis["session_id"]
        return self.send(envelope, expected)

    def start(self):
        before = self.state()
        assert before["transport"] == "idle" and before["muted"] and before["output"] is None
        context = {"device_id": self.endpoint, "profile_id": "visible-queue"}
        self.command("output.select", output=dict(context, backend="alsa", route="system",
                     endpoint=self.endpoint, period_frames=256, buffer_frames=1024,
                     volume_mode="software", fidelity="compatible_conversion"))
        self.command("volume.set", millidecibels=-40000, ramp_frames=0)
        self.command("output.consent", **context)
        self.command("queue.append", path=str(self.fixture))
        self.command("sessions.start", expected=("accepted", "applied"), session=self.session,
                     source="local_file", device_id=self.endpoint, takeover=False, seekable=True)
        def prepared():
            s = self.state()
            assert s["transport"] != "failed", s.get("error")
            return s if s["muted"] and s.get("playback") else None
        self.wait_for(prepared)
        self.command("mute.set", muted=False)
        self.wait_for(lambda: self.bytes > 0)
        return self.wait_for(lambda: self.check_progress())

    def check_progress(self, revision=None):
        assert self.error is None, self.error
        state = self.state()
        assert state["session_id"] == self.session and state["source"] == "local_file"
        assert state["output"]["endpoint"] == self.endpoint and state["output_consented"]
        assert not state["muted"] and state["error"] is None and state["software_gain_db"] == -40
        if revision is not None:
            assert state["revision"] == revision, state["revision"]
        if state["transport"] == "playing" and (state.get("playback") or {}).get("submitted_frames", 0) > 0:
            return state
        return None

    def finish(self):
        self.command("sessions.stop", expected=("accepted", "applied"))
        def stopped():
            s = self.state()
            return s if s["transport"] == "idle" and s["muted"] and s["session_id"] is None else None
        return self.wait_for(stopped)
