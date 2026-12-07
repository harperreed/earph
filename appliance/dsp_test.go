// ABOUTME: Exercises the room controller against a private engine and its real PCM renderer.
// ABOUTME: Checks equalizer attenuation, preset bounds, observed artwork, and idle behavior.
package main

import (
	"bytes"
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"image/png"
	"math"
	"os"
	"os/exec"
	"path/filepath"
	"testing"
	"time"
)

func nativeDSPTestBinary(t *testing.T) string {
	t.Helper()
	binary := os.Getenv("EARPH_ENGINE")
	if binary == "" {
		binary = "earph-engine"
	}
	path, err := exec.LookPath(binary)
	if err != nil {
		if os.Getenv("EARPH_ENGINE") != "" {
			t.Fatal(err)
		}
		t.Skip("put earph-engine on PATH to run native DSP tests")
	}
	return path
}

func TestIdleOwnerDSP(t *testing.T) {
	binary := nativeDSPTestBinary(t)
	runtime, err := os.MkdirTemp("", "room-dsp-")
	if err != nil {
		t.Fatal(err)
	}
	defer os.RemoveAll(runtime)
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	process := exec.CommandContext(ctx, binary, "owner", "--runtime", runtime)
	if err := process.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() { process.Process.Kill(); process.Wait() }()
	for {
		_, err = os.Stat(filepath.Join(runtime, "endpoint.json"))
		if err == nil {
			break
		}
		if ctx.Err() != nil {
			t.Fatal(ctx.Err())
		}
		time.Sleep(10 * time.Millisecond)
	}
	status, err := ReadListening(ctx, runtime)
	if err != nil {
		t.Fatal(err)
	}
	if status.CoverID != 0 || status.Title != "" || status.ReceivedFormat != "" || status.GraphState != "bypass" {
		t.Fatalf("unexpected idle observations %+v", status)
	}
	_, err = ApplyDSP(ctx, runtime, DSPPreset{Name: "Desk", PreampDB: -3}, false)
	if !errors.Is(err, ErrNoStream) {
		t.Fatalf("expected no live stream, got %v", err)
	}
}

func TestNativePreampAndPeakingEQ(t *testing.T) {
	native := nativeDSPTestBinary(t)
	dir := t.TempDir()
	const frames = 4800
	var wav bytes.Buffer
	wav.WriteString("RIFF")
	binary.Write(&wav, binary.LittleEndian, uint32(36+frames*2))
	wav.WriteString("WAVEfmt ")
	binary.Write(&wav, binary.LittleEndian, uint32(16))
	for _, v := range []uint16{1, 1} {
		binary.Write(&wav, binary.LittleEndian, v)
	}
	for _, v := range []uint32{48000, 96000} {
		binary.Write(&wav, binary.LittleEndian, v)
	}
	for _, v := range []uint16{2, 16} {
		binary.Write(&wav, binary.LittleEndian, v)
	}
	wav.WriteString("data")
	binary.Write(&wav, binary.LittleEndian, uint32(frames*2))
	for i := range frames {
		binary.Write(&wav, binary.LittleEndian, int16(math.Round(10000*math.Sin(2*math.Pi*float64(i)/48))))
	}
	source := filepath.Join(dir, "tone.wav")
	if err := os.WriteFile(source, wav.Bytes(), 0600); err != nil {
		t.Fatal(err)
	}
	preset := DSPPreset{Name: "Desk", PreampDB: -6, Bands: []EQBand{{FrequencyHz: 1000, GainDB: -6, Q: 1}}}
	intent, err := dspIntent(preset, false, map[string]any{"sample_rate_hz": 48000, "channels": "mono", "representation": "signed16"}, 64)
	if err != nil {
		t.Fatal(err)
	}
	graph, err := json.Marshal(intent["graph"])
	if err != nil {
		t.Fatal(err)
	}
	file := filepath.Join(dir, "graph.json")
	if err := os.WriteFile(file, graph, 0600); err != nil {
		t.Fatal(err)
	}
	capture := filepath.Join(dir, "render")
	output, err := exec.Command(native, "render-graph", "--graph", file, "--output", capture, "--sample-format", "signed16", "--gain-db", "0", "--ramp-frames", "0", "--quantum", "64", "--", source).CombinedOutput()
	if err != nil {
		t.Fatalf("%v: %s", err, output)
	}
	pcm, err := os.ReadFile(filepath.Join(capture, "capture.pcm"))
	if err != nil {
		t.Fatal(err)
	}
	if len(pcm) < frames*2 {
		t.Fatalf("got %d PCM bytes", len(pcm))
	}
	peak := 0
	// Measure the steady tone before the renderer flushes the EQ tail.
	for i := frames; i < frames*2; i += 2 {
		sample := int(int16(binary.LittleEndian.Uint16(pcm[i:])))
		peak = max(peak, sample)
	}
	if peak < 2508 || peak > 2516 {
		t.Fatalf("expected -12 dB at 1 kHz; got peak %d", peak)
	}
}

func TestDSPValidationAndBypass(t *testing.T) {
	p := DSPPreset{Name: "Flat"}
	for _, bad := range []DSPPreset{{Name: " "}, {Name: "Room", PreampDB: math.Inf(1)}, {Name: "Room", Bands: []EQBand{{FrequencyHz: 30, GainDB: -1, Q: 0}}}} {
		if ValidateDSP(bad) == nil {
			t.Fatalf("accepted invalid preset %+v", bad)
		}
	}
	intent, err := dspIntent(p, true, map[string]any{"sample_rate_hz": 44100, "channels": "stereo", "representation": "signed24"}, 256)
	if err != nil {
		t.Fatal(err)
	}
	if dspMap(intent["processing"])["output_representation"] != "signed24" {
		t.Fatal("configured DSP must preserve the negotiated 24-bit Sendspin offer")
	}
	nodes := intent["graph"].(map[string]any)["nodes"].([]map[string]any)
	if len(nodes) != 2 || nodes[0]["id"] != "in" || nodes[1]["id"] != "out" {
		t.Fatal("bypass retained a filter")
	}
}

func TestRoomCoverPNG(t *testing.T) {
	art := map[string]any{"width": 1, "height": 1, "rgba": "/wAA/w=="}
	data, err := coverPNG(art)
	if err != nil {
		t.Fatal(err)
	}
	image, err := png.Decode(bytes.NewReader(data))
	if err != nil {
		t.Fatal(err)
	}
	r, g, b, a := image.At(0, 0).RGBA()
	if r != 0xffff || g != 0 || b != 0 || a != 0xffff {
		t.Fatal("wrong cover color")
	}
	art["height"] = 65535
	if _, err := coverPNG(art); err == nil {
		t.Fatal("accepted invalid thumbnail bounds")
	}
}

func TestCoverScopeFollowsTheOwnerAndSession(t *testing.T) {
	epochs := map[string]any{"session": json.Number("9007199254740992"), "stream": json.Number("3")}
	state := map[string]any{"owner_id": "a", "session_id": "room", "epochs": epochs}
	first := coverScope(state)
	if first == "" {
		t.Fatal("missing scope for an active session")
	}
	epochs["stream"] = json.Number("4")
	state["revision"] = 10
	if coverScope(state) != first {
		t.Fatal("ordinary progress or track changes invalidated the album cover")
	}
	epochs["session"] = json.Number("9007199254740993")
	next := coverScope(state)
	if next == "" || next == first {
		t.Fatal("a rejoin must distinguish the same cover number")
	}
	state["owner_id"] = "b"
	if scope := coverScope(state); scope == "" || scope == next {
		t.Fatal("a replacement owner must have a different cover scope")
	}
	delete(state, "owner_id")
	if coverScope(state) != "" {
		t.Fatal("an unknown owner cannot identify a session's artwork")
	}
}
