// ABOUTME: Checks that a slow read of one player never reaches a room that has moved on to another.
// ABOUTME: Joins through the built player while a scripted Engine reply waits on the test.
package main

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// scriptedEngine answers each query from state.json. While the hold file exists, a state read keeps its answer back.
const scriptedEngine = `#!/bin/sh
cd "${0%/*}" || exit 1
request=$(cat)
id=$(printf %s "$request" | sed 's/.*"request_id":"\([^"]*\)".*/\1/')
value='{"graph_epoch":1}'
case $request in
*state.get*)
	value=$(cat state.json)
	if [ -e hold ]; then
		: >held
		while [ -e hold ]; do sleep 0.01; done
	fi
	;;
esac
printf '{"receipt":{"request_id":"%s","status":"applied","result":{"value":%s}}}' "$id" "$value"
`

type listeningRoom struct {
	*testing.T
	*room
	dir string
}

type listeningView struct {
	Listening    ListeningObservation
	SoundMessage string `json:"sound_message"`
	SoundState   string `json:"sound_state"`
}

// newListeningRoom returns a room that already plays track A, and saved a bypass for its streams.
func newListeningRoom(t *testing.T) listeningRoom {
	t.Helper()
	cli := os.Getenv("EARPH_ROOM_TEST_CLI")
	if cli == "" {
		t.Skip("set EARPH_ROOM_TEST_CLI to the built earph binary")
	}
	dir := roomRuntimeDir(t)
	write := func(name, text string, mode os.FileMode) string {
		path := filepath.Join(dir, name)
		if err := os.WriteFile(path, []byte(text), mode); err != nil {
			t.Fatal(err)
		}
		return path
	}
	t.Setenv("ALSA_CONFIG_PATH", write("alsa.conf", "ctl.hw { @args [ CARD ] @args.CARD { type string } type hw card $CARD }\npcm.room_fixture { type null hint { show on description \"Room fixture output\" } }\n", 0600))
	t.Setenv("DBUS_SESSION_BUS_ADDRESS", "unix:path="+filepath.Join(dir, "absent"))
	t.Setenv("EARPH_ENGINE", write("engine-script", scriptedEngine, 0700))
	r, err := openRoom(filepath.Join(dir, "state"), cli)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(r.player.Stop)
	cfg := r.snapshot()
	cfg.Wanted = true
	cfg.Player = PlayerConfig{Name: "Room A", Server: "192.168.1.5", Output: "room_fixture", VolumeDB: -40}
	cfg.AppliedPreset, cfg.Bypass = &DSPPreset{Name: "Flat"}, true
	if err := r.save(cfg); err != nil {
		t.Fatal(err)
	}
	l := listeningRoom{t, r, dir}
	// Start a real player, so that a repeated join of Room A takes the retry path.
	l.command("join", joinRoomA, 200)
	if l.player.State().Phase == "idle" {
		t.Fatal("room A has no player to replace")
	}
	l.play("A")
	l.refresh(context.Background())
	if view := l.view(); view.Listening.Title != "A" || view.SoundMessage != "EQ bypassed." {
		t.Fatalf("room did not start on track A: %+v", view)
	}
	return l
}

// play sets what the Engine reports. Both players use one stream ID, as a repeated join can.
func (l listeningRoom) play(title string) {
	l.Helper()
	state := fmt.Sprintf(`{"source":"sendspin","owner_id":"o","session_id":"s","epochs":{"session":1,"stream":1},"output_consented":true,"output":{"period_frames":480},"software_gain_db":-40,"sendspin_now_playing":{"title":%q},"sendspin_playback":{"phase":"streaming","received_format":{"format":{"sample_rate_hz":48000,"channels":"stereo","representation":"signed16"}}}}`, title)
	if err := os.WriteFile(filepath.Join(l.dir, "state.json"), []byte(state), 0600); err != nil {
		l.Fatal(err)
	}
}

func (l listeningRoom) request(method, path, body string) *httptest.ResponseRecorder {
	req := httptest.NewRequest(method, "https://room.invalid/api/"+path, strings.NewReader(body))
	req.Header.Set("Origin", "https://room.invalid")
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("Cookie", cookieName+"="+l.session("4102444800"))
	w := httptest.NewRecorder()
	l.handler().ServeHTTP(w, req)
	return w
}

func (l listeningRoom) view() listeningView {
	l.Helper()
	var view listeningView
	response := l.request("GET", "room", "")
	if err := json.Unmarshal(response.Body.Bytes(), &view); err != nil {
		l.Fatal(err)
	}
	return view
}

func (l listeningRoom) command(path, body string, want int) {
	l.Helper()
	if response := l.request("POST", path, body); response.Code != want {
		l.Fatalf("%s returned %d %s", path, response.Code, response.Body)
	}
}

// during runs a command while a read of track A waits for its answer, then lets that read finish.
// The command must end within the three seconds that the room gives a read.
func (l listeningRoom) during(command func()) {
	l.Helper()
	began := time.Now()
	hold, held := filepath.Join(l.dir, "hold"), filepath.Join(l.dir, "held")
	if err := os.WriteFile(hold, nil, 0600); err != nil {
		l.Fatal(err)
	}
	done := make(chan struct{})
	go func() { defer close(done); l.refresh(context.Background()) }()
	deadline := time.Now().Add(3 * time.Second)
	for {
		if _, err := os.Stat(held); err == nil {
			break
		}
		if time.Now().After(deadline) {
			l.Fatal("the read never reached the Engine")
		}
		time.Sleep(5 * time.Millisecond)
	}
	command()
	if err := os.Remove(hold); err != nil {
		l.Fatal(err)
	}
	<-done
	// A read that timed out reports nothing, which would look like a discarded one.
	if elapsed := time.Since(began); elapsed >= 3*time.Second {
		l.Fatalf("the held read timed out after %v, so this run proves nothing", elapsed)
	}
}

const (
	joinRoomA   = `{"name":"Room A","server":"192.168.1.5","output":"room_fixture"}`
	joinRoomB   = `{"name":"Room B","server":"192.168.1.6","output":"room_fixture"}`
	joinMissing = `{"name":"Room B","server":"192.168.1.6","output":"missing"}`
)

func TestReadOfReplacedPlayerIsDiscarded(t *testing.T) {
	for name, replace := range map[string]func(listeningRoom){
		"join":             func(l listeningRoom) { l.command("join", joinRoomB, 200) },
		"pair":             func(l listeningRoom) { l.command("pair", joinRoomB, 200) },
		"retry":            func(l listeningRoom) { l.command("join", joinRoomA, 200) },
		"leave and rejoin": func(l listeningRoom) { l.command("leave", "{}", 200); l.command("join", joinRoomA, 200) },
	} {
		t.Run(name, func(t *testing.T) {
			l := newListeningRoom(t)
			l.during(func() {
				replace(l)
				if view := l.view(); view != (listeningView{}) {
					t.Errorf("the replaced player is still shown: %+v", view)
				}
			})
			if view := l.view(); view != (listeningView{}) {
				t.Errorf("a read of the replaced player was published: %+v", view)
			}
			l.play("B")
			l.refresh(context.Background())
			if view := l.view(); view.Listening.Title != "B" || view.SoundMessage != "EQ bypassed." {
				t.Errorf("the first read of the new player did not show it and apply its sound: %+v", view)
			}
		})
	}
}

func TestReadIsDiscardedWhenUnsavedJoinStopsThePlayer(t *testing.T) {
	l := newListeningRoom(t)
	file := filepath.Join(l.room.dir, "room.json")
	if err := os.Remove(file); err != nil {
		t.Fatal(err)
	}
	if err := os.Mkdir(file, 0700); err != nil {
		t.Fatal(err)
	}
	l.during(func() { l.command("join", joinRoomB, 503) })
	if view := l.view(); view != (listeningView{}) || l.player.State().Phase != "idle" {
		t.Errorf("a stopped player is still shown: %+v, %+v", view, l.player.State())
	}
}

func TestReadSurvivesRejectedReplacement(t *testing.T) {
	l := newListeningRoom(t)
	l.play("A2")
	l.during(func() { l.command("join", joinMissing, 400) })
	if view := l.view(); view.Listening.Title != "A2" || view.SoundMessage != "EQ bypassed." {
		t.Errorf("a rejected join disturbed the current player: %+v", view)
	}
}

func TestReadOlderThanGainChangeIsDiscarded(t *testing.T) {
	l := newListeningRoom(t)
	l.play("A2")
	l.during(func() {
		l.commands.Lock()
		defer l.commands.Unlock()
		if err := l.saveGain(l.snapshot(), true, func(obs *ListeningObservation) { obs.VolumeDB = "-20.000" }); err != nil {
			t.Fatal(err)
		}
	})
	if view := l.view(); view.Listening.Title != "A" || view.Listening.VolumeDB != "-20.000" {
		t.Errorf("a read from before the gain change was published: %+v", view.Listening)
	}
	l.refresh(context.Background())
	if view := l.view(); view.Listening.Title != "A2" || view.Listening.VolumeDB != "-40" {
		t.Errorf("the next read did not publish the Engine's state: %+v", view.Listening)
	}
}

func TestUnsavedControlSaysItWaitsForThePlayer(t *testing.T) {
	l := newListeningRoom(t)
	l.player.helperGone()
	file := filepath.Join(l.room.dir, "room.json")
	if err := os.Remove(file); err != nil {
		t.Fatal(err)
	}
	if err := os.Mkdir(file, 0700); err != nil {
		t.Fatal(err)
	}
	response := l.request("POST", "volume", `{"db":-20}`)
	if response.Code != 503 || !strings.Contains(response.Body.String(), "next connection") {
		t.Errorf("a kept but unsaved volume returned %d %s", response.Code, response.Body)
	}
}

func TestSoundStatusFollowsTheStream(t *testing.T) {
	l := newListeningRoom(t)
	if view := l.view(); view.SoundState != "bypassed" {
		t.Errorf("an applied bypass is reported as %q", view.SoundState)
	}
	if err := os.WriteFile(filepath.Join(l.dir, "state.json"), []byte(`{"source":null,"owner_id":"o"}`), 0600); err != nil {
		t.Fatal(err)
	}
	l.refresh(context.Background())
	if view := l.view(); view.Listening.StreamID != "" || view.SoundState != "saved" || view.SoundMessage != "Saved for the next stream." {
		t.Errorf("an ended stream still reports its sound: %+v", view)
	}
}
