// ABOUTME: Checks the appliance's native pairing and output contracts.
// ABOUTME: The integration case uses the built Linux player and an isolated ALSA hint.
package main

import (
	"context"
	"os"
	"path/filepath"
	"testing"
	"time"
)

func TestRoomAddress(t *testing.T) {
	for input, want := range map[string]string{"192.168.1.42": "ws://192.168.1.42:8927/sendspin", "192.168.1.42:9999": "ws://192.168.1.42:9999/sendspin", "fd42::12": "ws://[fd42::12]:8927/sendspin", "[fd42::12]:8928": "ws://[fd42::12]:8928/sendspin"} {
		got, err := roomAddress(input)
		if err != nil || got != want {
			t.Errorf("%s => %q, %v", input, got, err)
		}
	}
	for _, input := range []string{"", "--help", "example.local", "127.0.0.1", "169.254.1.2", "100.64.1.2", "ws://192.168.1.42/sendspin", "192.168.1.42:0", "192.168.1.42:90000"} {
		if _, err := roomAddress(input); err == nil {
			t.Errorf("accepted %q", input)
		}
	}
}

func TestExpiredPairingCodeIsHidden(t *testing.T) {
	p := NewPlayer("earph", t.TempDir())
	p.update(PlayerState{Phase: "pairing", Code: "123456", ExpiresAt: time.Now().Add(-time.Second)})
	if p.State().Code != "" {
		t.Fatal("expired code visible")
	}
}

func TestNativeRoomInventoryAndLockedStore(t *testing.T) {
	bin := os.Getenv("EARPH_ROOM_TEST_CLI")
	if bin == "" {
		t.Skip("set EARPH_ROOM_TEST_CLI to the built earph binary")
	}
	dir, err := os.MkdirTemp("", "room-")
	if err != nil {
		t.Fatal(err)
	}
	defer os.RemoveAll(dir)
	conf := filepath.Join(dir, "alsa.conf")
	if err := os.WriteFile(conf, []byte("ctl.hw { @args [ CARD ] @args.CARD { type string } type hw card $CARD }\npcm.room_fixture { type null hint { show on description \"Room fixture output\" } }\n"), 0600); err != nil {
		t.Fatal(err)
	}
	t.Setenv("ALSA_CONFIG_PATH", conf)
	t.Setenv("DBUS_SESSION_BUS_ADDRESS", "unix:path="+filepath.Join(dir, "absent"))
	p := NewPlayer(bin, filepath.Join(dir, "engine"))
	defer p.Stop()
	outputs, err := p.Outputs(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	found := false
	for _, d := range outputs {
		if d.ID == "room_fixture" {
			found = true
		}
	}
	if !found {
		t.Fatalf("outputs: %#v", outputs)
	}
	if err := p.Connect(PlayerConfig{Name: "Test room", Server: "192.168.1.5", Output: "room_fixture", VolumeDB: -40}); err != nil {
		t.Fatal(err)
	}
	deadline := time.Now().Add(15 * time.Second)
	for time.Now().Before(deadline) && p.State().Phase != "error" {
		time.Sleep(20 * time.Millisecond)
	}
	s := p.State()
	if s.Phase != "error" || s.Code != "" {
		t.Fatalf("missing keyring produced %#v", s)
	}
	p.Stop()
	if p.State().Phase != "idle" {
		t.Fatal("owner did not stop")
	}
}

func TestUnlistedOutputCannotReplaceAnActiveRoom(t *testing.T) {
	bin := os.Getenv("EARPH_ROOM_TEST_CLI")
	if bin == "" {
		t.Skip("set EARPH_ROOM_TEST_CLI to the built earph binary")
	}
	dir, err := os.MkdirTemp("", "room-")
	if err != nil {
		t.Fatal(err)
	}
	defer os.RemoveAll(dir)
	conf := filepath.Join(dir, "alsa.conf")
	if err := os.WriteFile(conf, []byte("ctl.hw { @args [ CARD ] @args.CARD { type string } type hw card $CARD }\npcm.room_fixture { type null hint { show on description \"Private fixture\" } }\n"), 0600); err != nil {
		t.Fatal(err)
	}
	t.Setenv("ALSA_CONFIG_PATH", conf)
	p := NewPlayer(bin, filepath.Join(dir, "engine"))
	defer p.Stop()
	cfg := PlayerConfig{Server: "192.168.1.5", Name: "Test room", Output: "file:" + filepath.Join(dir, "unlisted"), VolumeDB: -40}
	p.update(PlayerState{Phase: "connected"})
	for _, action := range []func(PlayerConfig) error{p.Connect, p.Pair} {
		if action(cfg) == nil {
			t.Fatal("accepted unlisted ALSA endpoint")
		}
		if p.State().Phase != "connected" {
			t.Fatal("stopped room while rejecting replacement")
		}
	}
	if err := p.Join(cfg); err != nil {
		t.Fatalf("boot with missing DAC: %v", err)
	}
	deadline := time.Now().Add(5 * time.Second)
	for p.State().Phase != "retrying" && time.Now().Before(deadline) {
		time.Sleep(10 * time.Millisecond)
	}
	if p.State().Phase != "retrying" {
		t.Fatal("boot did not wait for saved output")
	}
	if _, err := os.Stat(filepath.Join(dir, "unlisted")); !os.IsNotExist(err) {
		t.Fatal("unlisted endpoint was opened")
	}
}
