// ABOUTME: Exercises room DSP over a paired native Sendspin connection with a file-backed ALSA output.
// ABOUTME: Uses the repository's pinned Python server and synthetic credential fixture in a private runtime.
package main

import (
	"bufio"
	"bytes"
	"context"
	"crypto/ecdh"
	"encoding/base64"
	"encoding/binary"
	"encoding/json"
	"fmt"
	"math"
	"net/netip"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestLiveSendspinDSP(t *testing.T) {
	peerBin, helper, address := os.Getenv("EARPH_SENDSPIN_PEER"), os.Getenv("EARPH_ROOM_TEST_HELPER"), os.Getenv("EARPH_ROOM_TEST_IP")
	if peerBin == "" || helper == "" || address == "" {
		t.Skip("set EARPH_SENDSPIN_PEER, EARPH_ROOM_TEST_HELPER and EARPH_ROOM_TEST_IP to run the isolated Sendspin peer")
	}
	ip, err := netip.ParseAddr(address)
	if err != nil || !ip.IsPrivate() || !ip.Is4() {
		t.Fatal("use a local private IPv4 test interface")
	}
	native := nativeDSPTestBinary(t)
	dir, err := os.MkdirTemp("", "room-live-")
	if err != nil {
		t.Fatal(err)
	}
	defer os.RemoveAll(dir)
	runtime := filepath.Join(dir, "rt")
	capture := filepath.Join(dir, "capture.pcm")
	alsa := filepath.Join(dir, "alsa.conf")
	endpoint := fmt.Sprintf("room_test_%d", os.Getpid())
	if err := os.WriteFile(alsa, []byte(fmt.Sprintf("pcm.null { type null }\npcm.%s { type file slave.pcm null file %q format raw }\n", endpoint, capture)), 0600); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 23*time.Second)
	defer cancel()
	server := exec.CommandContext(ctx, peerBin, "../crates/earph-engine/tests/support/sendspin_player_server.py", address)
	var serverLog bytes.Buffer
	server.Stderr = &serverLog
	in, err := server.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	out, err := server.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := server.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() {
		in.Close()
		server.Process.Kill()
		server.Wait()
		if t.Failed() {
			t.Log(serverLog.String())
		}
	}()
	send := func(m map[string]any) {
		t.Helper()
		if err := json.NewEncoder(in).Encode(m); err != nil {
			t.Fatal(err)
		}
	}
	scanner := bufio.NewScanner(out)
	stage := func(want string) map[string]any {
		t.Helper()
		for scanner.Scan() {
			var m map[string]any
			if err := json.Unmarshal(scanner.Bytes(), &m); err != nil {
				t.Fatal(err)
			}
			if m["stage"] == want {
				return m
			}
		}
		t.Fatalf("Sendspin peer ended before %s", want)
		return nil
	}
	// These public test vectors match crates/earph-engine/tests/support/sendspin_player_peer.rs.
	key, err := ecdh.X25519().NewPrivateKey(bytes.Repeat([]byte{9}, 32))
	if err != nil {
		t.Fatal(err)
	}
	send(map[string]any{"server_private": strings.Repeat("0b", 32), "psk": strings.Repeat("5a", 32), "client_id": base64.RawURLEncoding.EncodeToString(key.PublicKey().Bytes())})
	ready := stage("ready")
	target := fmt.Sprintf("ws://%s:%.0f/sendspin", address, ready["port"])
	owner := exec.CommandContext(ctx, native, "owner", "--runtime", runtime, "--sendspin-server", target, "--server-key", dspString(ready["server_id"]), "--credential-helper", helper, "--credential-store", "fixture:owner:"+dir, "--credential-lock", filepath.Join(dir, "pair.lock"))
	owner.Env = append(os.Environ(), "ALSA_CONFIG_PATH="+alsa)
	var ownerLog bytes.Buffer
	owner.Stderr = &ownerLog
	if err := owner.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() {
		owner.Process.Kill()
		owner.Wait()
		if t.Failed() {
			t.Log(ownerLog.String())
		}
	}()
	query := func(method string) map[string]any {
		t.Helper()
		s, err := EngineQuery(ctx, runtime, map[string]any{"method": method})
		if err != nil {
			t.Fatal(err)
		}
		return s
	}
	wait := func(condition func() bool) {
		t.Helper()
		for !condition() {
			if ctx.Err() != nil {
				t.Fatal(ctx.Err())
			}
			time.Sleep(20 * time.Millisecond)
		}
	}
	wait(func() bool { _, err := os.Stat(filepath.Join(runtime, "endpoint.json")); return err == nil })
	mutate := func(payload map[string]any) {
		t.Helper()
		_, err := settleDSP(ctx, runtime, payload, query("state.get"))
		if err != nil {
			t.Fatal(err)
		}
	}
	mutate(map[string]any{"method": "output.select", "output": map[string]any{"backend": "alsa", "route": "system", "endpoint": endpoint, "device_id": "room-test", "profile_id": "room-test", "period_frames": 480, "buffer_frames": 1920, "volume_mode": "software", "fidelity": "compatible_conversion"}})
	mutate(map[string]any{"method": "output.consent", "device_id": "room-test", "profile_id": "room-test"})
	mutate(map[string]any{"method": "volume.set", "millidecibels": 0, "ramp_frames": 0})
	join := EngineEnvelope(map[string]any{"method": "sources.sendspin.start", "device_id": "room-test", "listener_keep_muted": false}, query("state.get"))
	join["session_id"] = "room-live-test"
	reply, err := EngineRequest(ctx, runtime, join)
	if err != nil || dspMap(reply["receipt"])["status"] != "accepted" {
		t.Fatalf("join %v %v", reply, err)
	}
	stage("hello")
	stage("state")
	send(map[string]any{"command": "start"})
	stage("start")
	listen := func() ListeningObservation {
		t.Helper()
		o, err := ReadListening(ctx, runtime)
		if err != nil {
			t.Fatal(err)
		}
		return o
	}
	wait(func() bool { return listen().StreamID != "" })
	p := DSPPreset{Name: "Half", PreampDB: 20 * math.Log10(0.5), Bands: []EQBand{{FrequencyHz: 1000, GainDB: 0, Q: 1}}}
	apply := func(bypass bool) {
		t.Helper()
		if _, err := ApplyDSP(ctx, runtime, p, bypass); err != nil {
			t.Fatal(err)
		}
	}
	apply(false)
	o := listen()
	if o.GraphState != "active" || !o.Muted {
		t.Fatalf("activation did not leave a muted active graph: %+v", o)
	}
	mutate(map[string]any{"method": "mute.set", "muted": false})
	epoch := query("graph.inspect")["graph_epoch"]
	apply(false)
	if listen().Muted || query("graph.inspect")["graph_epoch"] != epoch {
		t.Fatal("reapplying the active preset interrupted playback")
	}
	play := func(offset int) {
		t.Helper()
		send(map[string]any{"command": "audio", "lead_us": 250000, "first_frame": offset, "frames": 4800, "preamble_frames": 2400})
		stage("sent")
		// Wait for the native output to consume the timestamped burst before changing its graph.
		wait(func() bool {
			b, err := os.ReadFile(capture)
			if err != nil {
				return false
			}
			var marker bytes.Buffer
			for i := offset + 100; i < offset+160; i++ {
				left := float64(i + 1)
				right := float64(-i - 1)
				if offset == 1000 {
					left /= 2
					right /= 2
				}
				binary.Write(&marker, binary.LittleEndian, int16(math.Round(left)))
				binary.Write(&marker, binary.LittleEndian, int16(math.Round(right)))
			}
			return bytes.Contains(b, marker.Bytes())
		})
	}
	play(1000)
	apply(true)
	if o := listen(); o.GraphState != "bypass" || !o.Muted {
		t.Fatalf("unexpected bypass observation %+v", o)
	}
	mutate(map[string]any{"method": "mute.set", "muted": false})
	play(10000)
	send(map[string]any{"command": "end"})
	stage("end")
	wait(func() bool { return listen().StreamID == "" })
	send(map[string]any{"command": "start"})
	stage("start")
	wait(func() bool { return listen().StreamID != "" })
	apply(true)
	if o := listen(); o.GraphState != "bypass" {
		t.Fatalf("next stream did not reconcile the saved bypass: %+v", o)
	}
	if listen().Muted {
		mutate(map[string]any{"method": "mute.set", "muted": false})
	}
	play(20000)
	mutate(map[string]any{"method": "sessions.stop"})
}
