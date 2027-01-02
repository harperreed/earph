// ABOUTME: Checks the room's live gain controls against a private, consented null output.
// ABOUTME: Exercises failed settings publication after accepted and rejected native controls.
package main

import (
	"context"
	"encoding/json"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestRoomLiveGainAfterSaveFailure(t *testing.T) {
	cli := os.Getenv("EARPH_ROOM_TEST_CLI")
	if cli == "" {
		t.Skip("set EARPH_ROOM_TEST_CLI to the built earph binary")
	}
	dir := roomRuntimeDir(t)
	alsa := filepath.Join(dir, "alsa.conf")
	if err := os.WriteFile(alsa, []byte("pcm.room_gain_null { type null }\n"), 0600); err != nil {
		t.Fatal(err)
	}
	t.Setenv("ALSA_CONFIG_PATH", alsa)
	r, err := openRoom(dir, cli)
	if err != nil {
		t.Fatal(err)
	}
	cfg := r.snapshot()
	cfg.Wanted = true
	cfg.Player.Output = "room_gain_null"
	if err := r.save(cfg); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	process := exec.CommandContext(ctx, nativeDSPTestBinary(t), "owner", "--runtime", r.runtime)
	if err := process.Start(); err != nil {
		t.Fatal(err)
	}
	defer func() { process.Process.Kill(); process.Wait() }()
	for {
		if _, err := os.Stat(filepath.Join(r.runtime, "endpoint.json")); err == nil {
			break
		}
		if ctx.Err() != nil {
			t.Fatal(ctx.Err())
		}
		time.Sleep(10 * time.Millisecond)
	}
	state := func() map[string]any {
		t.Helper()
		s, err := EngineQuery(ctx, r.runtime, map[string]any{"method": "state.get"})
		if err != nil {
			t.Fatal(err)
		}
		return s
	}
	mutate := func(payload map[string]any) {
		t.Helper()
		if _, err := settleDSP(ctx, r.runtime, payload, state()); err != nil {
			t.Fatal(err)
		}
	}
	mutate(map[string]any{"method": "output.select", "output": map[string]any{"backend": "alsa", "route": "system", "endpoint": "room_gain_null", "device_id": "room-test", "profile_id": "room-test", "period_frames": 480, "buffer_frames": 1920, "volume_mode": "software", "fidelity": "compatible_conversion"}})
	mutate(map[string]any{"method": "output.consent", "device_id": "room-test", "profile_id": "room-test"})
	// This test starts the Engine itself, so it also declares that the Engine accepts controls.
	r.player.helper = helperReady
	r.listening, err = ReadListening(ctx, r.runtime)
	if err != nil {
		t.Fatal(err)
	}
	handler := r.handler()
	request := func(method, path, body string) *httptest.ResponseRecorder {
		t.Helper()
		req := httptest.NewRequest(method, "https://room.invalid/api/"+path, strings.NewReader(body))
		req.Header.Set("Origin", "https://room.invalid")
		req.Header.Set("Content-Type", "application/json")
		req.Header.Set("Cookie", cookieName+"="+r.session("4102444800"))
		w := httptest.NewRecorder()
		handler.ServeHTTP(w, req)
		return w
	}
	file := filepath.Join(dir, "room.json")
	saved := file + ".saved"
	if err := os.Rename(file, saved); err != nil {
		t.Fatal(err)
	}
	if err := os.Mkdir(file, 0700); err != nil {
		t.Fatal(err)
	}
	for _, tc := range []struct {
		action, body string
		db           float64
		muted        bool
	}{
		{"volume", `{"db":-55.1236}`, -55.124, false}, {"mute", `{"muted":true}`, -55.124, true},
	} {
		response := request("POST", tc.action, tc.body)
		if response.Code != 503 || !strings.Contains(response.Body.String(), "applied") || !strings.Contains(response.Body.String(), "restart") {
			t.Errorf("%s returned %d %s", tc.action, response.Code, response.Body)
		}
		var view struct {
			Settings  settings
			Listening struct {
				VolumeDB      *float64 `json:"volume_db"`
				ListenerMuted *bool    `json:"listener_muted"`
			}
		}
		snapshot := request("GET", "room", "")
		if snapshot.Code != 200 {
			t.Fatal(snapshot.Code)
		}
		if err := json.Unmarshal(snapshot.Body.Bytes(), &view); err != nil {
			t.Fatal(err)
		}
		s := state()
		db, err := s["software_gain_db"].(json.Number).Float64()
		if err != nil || db != tc.db || s["listener_muted"] != tc.muted || s["muted"] != true {
			t.Fatal("unexpected native state", s)
		}
		if view.Listening.VolumeDB == nil || *view.Listening.VolumeDB != db || view.Listening.ListenerMuted == nil || *view.Listening.ListenerMuted != tc.muted {
			t.Errorf("%s: room observation differs from applied owner volume %v and local mute %v: %s", tc.action, db, tc.muted, snapshot.Body)
		}
		if view.Settings.Player != cfg.Player {
			t.Fatalf("stored preferences changed: %+v", view.Settings.Player)
		}
	}
	// Refuse a native gain change that exceeds the owner's cap.
	mutate(map[string]any{"method": "volume.caps.set", "software_millidecibels": -50000, "hardware_millidecibels": nil})
	res := request("POST", "volume", `{"db":-10}`)
	if res.Code != 409 || strings.Contains(res.Body.String(), "applied") {
		t.Errorf("rejected native volume returned %d %s", res.Code, res.Body)
	}
	if err := os.Remove(file); err != nil {
		t.Fatal(err)
	}
	if err := os.Rename(saved, file); err != nil {
		t.Fatal(err)
	}
	fresh, err := openRoom(dir, cli)
	if err != nil || fresh.snapshot().Player != cfg.Player {
		t.Fatal("restart lost the saved preferences", err)
	}
}
