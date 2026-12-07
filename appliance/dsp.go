// ABOUTME: Maps room presets and live Sendspin observations to the engine's private control protocol.
// ABOUTME: Binds EQ changes to observed formats and waits for the engine to confirm activation.
package main

import (
	"bytes"
	"context"
	"crypto/rand"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"image"
	"image/png"
	"io"
	"math"
	"os"
	"os/exec"
	"reflect"
	"strconv"
	"strings"
	"time"
	"unicode"
)

type EQBand struct {
	FrequencyHz float64 `json:"frequency_hz"`
	GainDB      float64 `json:"gain_db"`
	Q           float64 `json:"q"`
}

type DSPPreset struct {
	Name     string   `json:"name"`
	PreampDB float64  `json:"preamp_db"`
	Bands    []EQBand `json:"bands"`
}

var ErrNoStream = errors.New("start playback in Music Assistant before applying DSP")

func inRange(n, low, high float64) bool { return n >= low && n <= high }

func ValidateDSP(p DSPPreset) error {
	if p.Name == "" || strings.TrimSpace(p.Name) != p.Name || len(p.Name) > 80 || strings.IndexFunc(p.Name, unicode.IsControl) >= 0 {
		return errors.New("use a preset name of 1 to 80 bytes without surrounding spaces or control characters")
	}
	if !inRange(p.PreampDB, -60, 0) {
		return errors.New("choose a preamp level from −60 to 0 dB")
	}
	if len(p.Bands) > 12 {
		return errors.New("use at most 12 equalizer bands")
	}
	for i, b := range p.Bands {
		if !inRange(b.FrequencyHz, 10, 20000) || !inRange(b.GainDB, -24, 24) || !inRange(b.Q, 0.1, 20) {
			return fmt.Errorf("band %d needs 10–20000 Hz, gain from −24 to 24 dB, and Q from 0.1 to 20", i+1)
		}
	}
	return nil
}

func dspMap(v any) map[string]any { m, _ := v.(map[string]any); return m }
func dspString(v any) string      { s, _ := v.(string); return s }
func dspUint(v any) (uint64, bool) {
	if v == nil {
		return 0, false
	}
	n, err := strconv.ParseUint(fmt.Sprint(v), 10, 64)
	return n, err == nil
}
func dspBool(v any) bool { return v == true }

func engineExecutable() string {
	if p := os.Getenv("EARPH_ENGINE"); p != "" {
		return p
	}
	return "earph-engine"
}

// The engine helper validates runtime ownership and socket permissions before opening private IPC.
func EngineRequest(ctx context.Context, runtime string, request map[string]any) (map[string]any, error) {
	const frameBytes = 1 << 20
	document, err := json.Marshal(request)
	if err != nil {
		return nil, err
	}
	if len(document) > frameBytes {
		return nil, errors.New("engine request exceeds the control frame limit")
	}
	ctx, cancel := context.WithTimeout(ctx, 4*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, engineExecutable(), "request", "--runtime", runtime)
	cmd.Stdin = bytes.NewReader(document)
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		return nil, err
	}
	if err = cmd.Start(); err != nil {
		return nil, err
	}
	response, readErr := io.ReadAll(io.LimitReader(stdout, frameBytes+2))
	if readErr != nil || len(response) > frameBytes+1 {
		cancel()
	}
	runErr := cmd.Wait()
	if readErr != nil {
		return nil, readErr
	}
	if len(response) > frameBytes+1 {
		return nil, errors.New("engine response exceeds the control frame limit")
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	if len(response) == 0 {
		if runErr != nil {
			return nil, fmt.Errorf("engine is unavailable: %w", runErr)
		}
		return nil, errors.New("engine returned no receipt")
	}
	var reply map[string]any
	decoder := json.NewDecoder(bytes.NewReader(response))
	decoder.UseNumber()
	if err = decoder.Decode(&reply); err != nil {
		return nil, errors.New("engine returned an unreadable receipt")
	}
	receipt := dspMap(reply["receipt"])
	if receipt == nil || receipt["request_id"] != request["request_id"] {
		return nil, errors.New("engine returned an unrecognized receipt")
	}
	return reply, nil
}

func EngineEnvelope(payload, state map[string]any) map[string]any {
	return map[string]any{"schema_version": 1, "request_id": "room-" + rand.Text(), "zone_id": "main", "owner_id": state["owner_id"], "session_id": state["session_id"], "expected_revision": state["revision"], "payload": payload}
}

func EngineResult(reply map[string]any) (map[string]any, error) {
	receipt := dspMap(reply["receipt"])
	if receipt["status"] != "applied" {
		cause := dspMap(receipt["error"])
		if msg := dspString(cause["message"]); msg != "" {
			return nil, fmt.Errorf("%s (%s)", msg, dspString(cause["code"]))
		}
		return nil, fmt.Errorf("engine operation %s", dspString(receipt["status"]))
	}
	return dspMap(dspMap(receipt["result"])["value"]), nil
}

func EngineQuery(ctx context.Context, runtime string, payload map[string]any) (map[string]any, error) {
	reply, err := EngineRequest(ctx, runtime, EngineEnvelope(payload, nil))
	if err != nil {
		return nil, err
	}
	value, err := EngineResult(reply)
	if err == nil && value == nil {
		return nil, errors.New("engine query returned no observations")
	}
	return value, err
}

func settleDSP(ctx context.Context, runtime string, payload, state map[string]any) (map[string]any, error) {
	envelope := EngineEnvelope(payload, state)
	for {
		response, err := EngineRequest(ctx, runtime, envelope)
		if err != nil {
			return nil, err
		}
		if dspMap(response["receipt"])["status"] != "accepted" {
			return EngineResult(response)
		}
		select {
		case <-ctx.Done():
			return nil, ctx.Err()
		case <-time.After(50 * time.Millisecond):
		}
	}
}

func dspIntent(p DSPPreset, bypass bool, format map[string]any, quantum any) (map[string]any, error) {
	if err := ValidateDSP(p); err != nil {
		return nil, err
	}
	rate, ok := dspUint(format["sample_rate_hz"])
	frames, framesOK := dspUint(quantum)
	channels, repr := dspString(format["channels"]), dspString(format["representation"])
	if !ok || rate == 0 || !framesOK || frames < 1 || frames > 8192 || (channels != "mono" && channels != "stereo") || (repr != "signed16" && repr != "signed24" && repr != "signed32") {
		return nil, errors.New("engine has no supported live PCM format and output period")
	}
	// Sendspin admits same-rate Float64 graphs. Bypass wires input directly to output.
	processing := map[string]any{"kind": "float64", "quantization": "round_ties_away_saturate_no_dither", "output_representation": repr}
	port := map[string]any{"domain": "pcm", "sample_rate_hz": rate, "channels": channels, "precision": "float64", "max_quantum_frames": frames}
	nodes := []map[string]any{}
	edges := []map[string]any{}
	add := func(id string, kind map[string]any) {
		if len(nodes) > 0 {
			edges = append(edges, map[string]any{"from": nodes[len(nodes)-1]["id"], "to": id, "from_port": 0, "to_port": 0})
		}
		nodes = append(nodes, map[string]any{"id": id, "kind": kind, "format": port})
	}
	add("in", map[string]any{"kind": "input"})
	if !bypass {
		add("preamp", map[string]any{"kind": "gain", "gain_linear": math.Pow(10, p.PreampDB/20)})
		for i, band := range p.Bands {
			if band.FrequencyHz > 0.45*float64(rate) {
				return nil, fmt.Errorf("band %d exceeds the live stream's %.0f Hz filter limit", i+1, 0.45*float64(rate))
			}
			add(fmt.Sprintf("eq%d", i+1), map[string]any{"kind": "peq", "filter": map[string]any{"kind": "peaking", "frequency_hz": band.FrequencyHz, "gain_db": band.GainDB, "q": band.Q}})
		}
	}
	add("out", map[string]any{"kind": "output"})
	graph := map[string]any{"schema_version": 1, "nodes": nodes, "edges": edges, "output": "out"}
	return map[string]any{"graph": graph, "processing": processing}, nil
}

func sameDSPIntent(a, b any) bool {
	// Rust emits whole-valued floating point parameters with a decimal point.
	normalize := func(v any) any {
		raw, _ := json.Marshal(v)
		var result any
		_ = json.Unmarshal(raw, &result)
		return result
	}
	return reflect.DeepEqual(normalize(a), normalize(b))
}

func ApplyDSP(ctx context.Context, runtime string, p DSPPreset, bypass bool) (string, error) {
	if err := ValidateDSP(p); err != nil {
		return "", err
	}
	ctx, cancel := context.WithTimeout(ctx, 12*time.Second)
	defer cancel()
	state, err := EngineQuery(ctx, runtime, map[string]any{"method": "state.get"})
	if err != nil {
		return "", err
	}
	playback := dspMap(state["sendspin_playback"])
	format := dspMap(dspMap(playback["received_format"])["format"])
	if state["source"] != "sendspin" || playback["phase"] != "streaming" || format == nil {
		return "", ErrNoStream
	}
	if !dspBool(state["output_consented"]) {
		return "", errors.New("select and approve an output before applying DSP")
	}
	intent, err := dspIntent(p, bypass, format, dspMap(state["output"])["period_frames"])
	if err != nil {
		return "", err
	}
	inspect, err := EngineQuery(ctx, runtime, map[string]any{"method": "graph.inspect"})
	if err != nil {
		return "", err
	}
	if dspBool(inspect["recovery_required"]) {
		return "", errors.New("engine graph requires recovery before applying DSP")
	}
	result := "active"
	if bypass {
		result = "bypass"
	}
	if inspect["active"] != nil && sameDSPIntent(intent, inspect["configured"]) || bypass && inspect["configured"] == nil && inspect["active"] == nil {
		return result, nil
	}
	intent["method"] = "graph.prepare"
	ready, err := settleDSP(ctx, runtime, intent, state)
	if err != nil {
		return "", err
	}
	token, hash := dspString(ready["token"]), dspString(dspMap(ready["preview"])["graph_hash"])
	if token == "" || hash == "" {
		return "", errors.New("engine preparation returned no active candidate")
	}
	current, err := EngineQuery(ctx, runtime, map[string]any{"method": "state.get"})
	if err != nil {
		return "", err
	}
	if current["owner_id"] != state["owner_id"] || current["session_id"] != state["session_id"] || !dspBool(current["output_consented"]) {
		return "", errors.New("playback changed during DSP preparation")
	}
	_, err = settleDSP(ctx, runtime, map[string]any{"method": "graph.commit", "token": token, "graph_hash": hash}, current)
	if err != nil {
		return "", err
	}
	inspect, err = EngineQuery(ctx, runtime, map[string]any{"method": "graph.inspect"})
	if err != nil {
		return "", err
	}
	if dspMap(inspect["active"])["graph_hash"] != hash {
		return "", errors.New("engine has not confirmed the active graph")
	}
	return result, nil
}

type ListeningObservation struct {
	VolumeDB      json.Number `json:"volume_db,omitempty"`
	ListenerMuted *bool       `json:"listener_muted,omitempty"`

	Phase          string  `json:"phase"`
	StreamID       string  `json:"stream_id,omitempty"`
	Title          string  `json:"title,omitempty"`
	Artist         string  `json:"artist,omitempty"`
	Album          string  `json:"album,omitempty"`
	PositionMS     *uint64 `json:"position_ms,omitempty"`
	DurationMS     *uint64 `json:"duration_ms,omitempty"`
	CoverID        uint64  `json:"cover_id,string,omitempty"`
	CoverScope     string  `json:"cover_scope,omitempty"`
	ReceivedFormat string  `json:"received_format,omitempty"`
	OutputFormat   string  `json:"output_format,omitempty"`
	GraphState     string  `json:"graph_state"`
	Muted          bool    `json:"muted"`
	ServerMuted    bool    `json:"server_muted"`
}

func pcmDescription(fact any) string {
	format := dspMap(dspMap(fact)["format"])
	rate, ok := dspUint(format["sample_rate_hz"])
	if !ok {
		return ""
	}
	channels := dspString(format["channels"])
	precision := map[string]string{"signed16": "16-bit", "signed24": "24-bit", "signed32": "32-bit", "float64": "64-bit float"}[dspString(format["representation"])]
	if precision == "" || channels == "" {
		return ""
	}
	return fmt.Sprintf("%g kHz · %s · %s", float64(rate)/1000, precision, channels)
}

func bypassConfigured(intent any) bool {
	graph := dspMap(dspMap(intent)["graph"])
	nodes, _ := graph["nodes"].([]any)
	if len(nodes) != 2 {
		return false
	}
	first := dspMap(dspMap(nodes[0])["kind"])["kind"]
	last := dspMap(dspMap(nodes[1])["kind"])["kind"]
	return first == "input" && last == "output"
}

// Cover IDs start over on each Sendspin join. The owner and session epoch identify that opening.
func coverScope(state map[string]any) string {
	owner, session := dspString(state["owner_id"]), dspString(state["session_id"])
	epoch, ok := dspUint(dspMap(state["epochs"])["session"])
	if owner == "" || session == "" || !ok {
		return ""
	}
	return fmt.Sprintf("%x", sha256.Sum256([]byte(fmt.Sprintf("%q/%q/%d", owner, session, epoch))))
}

func ReadListening(ctx context.Context, runtime string) (ListeningObservation, error) {
	var o ListeningObservation
	state, err := EngineQuery(ctx, runtime, map[string]any{"method": "state.get"})
	if err != nil {
		return o, err
	}
	inspect, err := EngineQuery(ctx, runtime, map[string]any{"method": "graph.inspect"})
	if err != nil {
		return o, err
	}
	playback := dspMap(state["sendspin_playback"])
	track := dspMap(state["sendspin_now_playing"])
	o.Title, o.Artist, o.Album = dspString(track["title"]), dspString(track["artist"]), dspString(track["album"])
	if n, ok := dspUint(track["position_ms"]); ok {
		o.PositionMS = &n
	}
	if n, ok := dspUint(track["duration_ms"]); ok {
		o.DurationMS = &n
	}
	if id, ok := dspUint(state["sendspin_cover_id"]); ok && id != 0 {
		o.CoverScope = coverScope(state)
		if o.CoverScope != "" {
			o.CoverID = id
		}
	}
	o.Phase = dspString(playback["phase"])
	if o.Phase == "" {
		o.Phase = "disconnected"
		if state["source"] == "sendspin" {
			o.Phase = "connecting"
		}
	}
	o.VolumeDB, _ = state["software_gain_db"].(json.Number)
	if muted, ok := state["listener_muted"].(bool); ok {
		o.ListenerMuted = &muted
	}
	o.Muted, o.ServerMuted = dspBool(state["muted"]), dspBool(playback["server_muted"])
	o.ReceivedFormat, o.OutputFormat = pcmDescription(playback["received_format"]), pcmDescription(playback["output_format"])
	if state["source"] == "sendspin" && o.ReceivedFormat != "" && o.Phase == "streaming" {
		epochs := dspMap(state["epochs"])
		o.StreamID = fmt.Sprintf("%v/%v/%v/%v/%v/%s", state["owner_id"], state["session_id"], epochs["session"], epochs["stream"], playback["reconnects"], o.ReceivedFormat)
	}
	switch {
	case dspBool(inspect["recovery_required"]):
		o.GraphState = "recovery_required"
	case inspect["active"] != nil && bypassConfigured(inspect["configured"]):
		o.GraphState = "bypass"
	case inspect["active"] != nil:
		o.GraphState = "active"
	case inspect["configured"] != nil:
		o.GraphState = "configured"
	default:
		o.GraphState = "bypass"
	}
	return o, nil
}

func ReadCover(ctx context.Context, runtime string, coverID uint64, scope string) ([]byte, error) {
	state, err := EngineQuery(ctx, runtime, map[string]any{"method": "state.get"})
	if err != nil {
		return nil, err
	}
	if id, ok := dspUint(state["sendspin_cover_id"]); !ok || id == 0 || id != coverID || state["session_id"] == nil || (scope != "" && scope != coverScope(state)) {
		return nil, errors.New("album artwork changed or is unavailable")
	}
	payload := map[string]any{"method": "sources.sendspin.cover", "cover_id": coverID, "include_detail": true}
	reply, err := EngineRequest(ctx, runtime, EngineEnvelope(payload, state))
	if err != nil {
		return nil, err
	}
	cover, err := EngineResult(reply)
	if err != nil {
		return nil, err
	}
	return coverPNG(cover)
}

func coverPNG(cover map[string]any) ([]byte, error) {
	const maxDetail = 256 * 1024
	if detail := dspString(cover["detail_png"]); detail != "" && len(detail) <= base64.StdEncoding.EncodedLen(maxDetail) {
		raw, err := base64.StdEncoding.DecodeString(detail)
		if err == nil && len(raw) <= maxDetail {
			header, err := png.DecodeConfig(bytes.NewReader(raw))
			if err == nil && header.Width >= 1 && header.Height >= 1 && header.Width <= 680 && header.Height <= 680 {
				return raw, nil
			}
		}
	}
	w, okW := dspUint(cover["width"])
	h, okH := dspUint(cover["height"])
	if !okW || !okH || w < 1 || h < 1 || w > 96 || h > 96 {
		return nil, errors.New("album artwork is unavailable")
	}
	size := int(w * h * 4)
	encoded := dspString(cover["rgba"])
	if len(encoded) != base64.StdEncoding.EncodedLen(size) {
		return nil, errors.New("album artwork has invalid dimensions")
	}
	raw, err := base64.StdEncoding.DecodeString(encoded)
	if err != nil || len(raw) != size {
		return nil, errors.New("album artwork is incomplete")
	}
	bitmap := &image.NRGBA{Pix: raw, Stride: int(w) * 4, Rect: image.Rect(0, 0, int(w), int(h))}
	var output bytes.Buffer
	if err := png.Encode(&output, bitmap); err != nil {
		return nil, err
	}
	return output.Bytes(), nil
}
