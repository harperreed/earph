// ABOUTME: Checks how the room supervises one playback helper through setup, faults and lost outputs.
// ABOUTME: Runs a scripted helper process that fails its setup on an outside control, as the real one does.
package main

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

// scriptedHelper plays the parts of the CLI that the supervisor runs. Files in its directory steer it.
const scriptedHelper = `#!/bin/sh
cd "${0%/*}" || exit 1
shift 2
echo "$*" >>calls
case "$1 $2" in
"devices --json")
	if [ -e unplugged ]; then echo '[]'; else echo '[{"endpoint":"dac","display_name":"DAC","selection":{}}]'; fi ;;
"sendspin paired")
	echo '["AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"]' ;;
"sendspin --json")
	: >starting
	until [ -e ready ]; do
		if [ -e disturbed ]; then
			echo 'earph: sources.sendspin.start was rejected: stale revision (STALE_REVISION)' >&2
			exit 3
		fi
		sleep 0.01
	done
	echo '{"phase":null,"transport":"preparing"}'
	until [ -e admitted ]; do sleep 0.01; done
	echo '{"phase":"awaiting_stream","transport":"buffering"}'
	until [ -e fault ]; do sleep 0.01; done
	rm fault
	echo '{"phase":"failed","error":"OUTPUT_FAULT","end":null}'
	echo 'earph: the Sendspin stream failed: OUTPUT_FAULT' >&2
	exit 1 ;;
"volume "* | "mute " | "unmute ")
	[ -e ready ] || : >disturbed ;;
esac
`

type supervised struct {
	*testing.T
	*Player
	dir string
}

func newSupervised(t *testing.T) supervised {
	t.Helper()
	dir := roomRuntimeDir(t)
	binary := filepath.Join(dir, "earph")
	if err := os.WriteFile(binary, []byte(scriptedHelper), 0700); err != nil {
		t.Fatal(err)
	}
	s := supervised{t, NewPlayer(binary, filepath.Join(dir, "engine")), dir}
	s.touch("admitted")
	t.Cleanup(s.Stop)
	return s
}

func (s supervised) touch(name string) {
	s.Helper()
	if err := os.WriteFile(filepath.Join(s.dir, name), nil, 0600); err != nil {
		s.Fatal(err)
	}
}

func (s supervised) calls() string {
	data, _ := os.ReadFile(filepath.Join(s.dir, "calls"))
	return string(data)
}

func (s supervised) until(what string, limit time.Duration, done func() bool) {
	s.Helper()
	for deadline := time.Now().Add(limit); !done(); time.Sleep(5 * time.Millisecond) {
		if time.Now().After(deadline) {
			s.Fatalf("%s never happened: %+v\n%s", what, s.State(), s.calls())
		}
	}
}

func (s supervised) phase(name string) func() bool {
	return func() bool { return s.State().Phase == name }
}

func (s supervised) exists(name string) func() bool {
	return func() bool { _, err := os.Stat(filepath.Join(s.dir, name)); return err == nil }
}

var supervisedConfig = PlayerConfig{Name: "Room", Server: "192.168.1.5", Output: "dac", VolumeDB: -40}

func TestControlsDuringHelperSetupWaitForTheHelper(t *testing.T) {
	s := newSupervised(t)
	// The server admits the player late. Audio can start only after that, so the controls must arrive before it.
	if err := os.Remove(filepath.Join(s.dir, "admitted")); err != nil {
		t.Fatal(err)
	}
	if err := s.Connect(supervisedConfig); err != nil {
		t.Fatal(err)
	}
	s.until("helper setup", 5*time.Second, s.exists("starting"))
	if live, err := s.SetVolume(context.Background(), -55); live || err != nil {
		t.Fatalf("volume during setup: live %v, %v", live, err)
	}
	if live, err := s.SetMuted(context.Background(), true); live || err != nil {
		t.Fatalf("mute during setup: live %v, %v", live, err)
	}
	s.touch("ready")
	s.until("the waiting controls", 5*time.Second, func() bool {
		return strings.HasSuffix(s.calls(), "volume -55.000\nmute\n")
	})
	s.touch("admitted")
	s.until("connection", 5*time.Second, s.phase("connected"))
	if live, err := s.SetVolume(context.Background(), -30); !live || err != nil {
		t.Errorf("volume on a ready helper: live %v, %v", live, err)
	}
	if calls := s.calls(); !strings.HasSuffix(calls, "volume -30.000\n") {
		t.Errorf("the ready helper did not receive a direct control:\n%s", calls)
	}
}

func TestVolumeIsKeptWhileNoHelperRuns(t *testing.T) {
	s := newSupervised(t)
	s.touch("unplugged")
	if err := s.Join(supervisedConfig); err != nil {
		t.Fatal(err)
	}
	s.until("wait for the output", 5*time.Second, s.phase("retrying"))
	if live, err := s.SetVolume(context.Background(), -60); live || err != nil {
		t.Fatalf("volume without a helper: live %v, %v", live, err)
	}
	s.touch("ready")
	if err := os.Remove(filepath.Join(s.dir, "unplugged")); err != nil {
		t.Fatal(err)
	}
	s.until("connection", 10*time.Second, s.phase("connected"))
	if calls := s.calls(); !strings.Contains(calls, "--volume -60.000") {
		t.Errorf("the helper did not start at the level chosen while it was absent:\n%s", calls)
	}
}

func TestUnpluggedOutputIsAwaitedButAPresentFaultyOneIsNot(t *testing.T) {
	s := newSupervised(t)
	s.touch("ready")
	if err := s.Connect(supervisedConfig); err != nil {
		t.Fatal(err)
	}
	s.until("connection", 5*time.Second, s.phase("connected"))
	s.touch("unplugged")
	s.touch("fault")
	s.until("wait for the output", 5*time.Second, s.phase("retrying"))
	if err := os.Remove(filepath.Join(s.dir, "unplugged")); err != nil {
		t.Fatal(err)
	}
	s.until("reconnection", 10*time.Second, s.phase("connected"))
	s.touch("fault")
	s.until("a fault that needs attention", 5*time.Second, s.phase("error"))
}
