// ABOUTME: Exercises the room test workspace with an interrupted test and a real HTTPS receiver.
// ABOUTME: Checks that failed and panicking Go tests release the room, its tracer and its state.
package main

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"testing"
	"time"
)

func TestRoomWorkspaceCleanup(t *testing.T) {
	mode := os.Getenv("EARPH_ROOM_CLEANUP_CASE")
	if mode == "serve" {
		fmt.Fprintf(os.Stderr, "room-pid=%d\n", os.Getpid())
		state := os.Getenv("EARPH_ROOM_CLEANUP_STATE")
		if os.Getenv("EARPH_ROOM_CLEANUP_TRACE") == "1" {
			if err := saveSettings(state, initialSettings()); !errors.Is(err, syscall.EIO) {
				t.Fatalf("expected traced directory fsync to fail: %v", err)
			}
		}
		if err := run([]string{"serve", "-state", state, "-listen", "127.0.0.1:0"}); err != nil {
			t.Fatal(err)
		}
		return
	}
	if mode != "" {
		startRoomBeforeFailure(t, mode)
		return
	}
	for _, mode := range []string{"failure", "panic"} {
		t.Run(mode, func(t *testing.T) {
			base := t.TempDir()
			receipt := filepath.Join(base, "receipt")
			ctx, cancel := context.WithTimeout(t.Context(), 15*time.Second)
			defer cancel()
			cmd := exec.CommandContext(ctx, "../scripts/test-workspace", "--", os.Args[0], "-test.run=^TestRoomWorkspaceCleanup$")
			cmd.Cancel = func() error { return cmd.Process.Signal(syscall.SIGTERM) }
			cmd.WaitDelay = 10 * time.Second
			cmd.Env = append(os.Environ(), "EARPH_TEST_TMP_BASE="+base, "EARPH_ROOM_CLEANUP_CASE="+mode, "EARPH_ROOM_CLEANUP_RECEIPT="+receipt)
			output, err := cmd.CombinedOutput()
			if err == nil || !bytes.Contains(output, []byte("intentional room "+mode)) || ctx.Err() != nil {
				t.Fatalf("unexpected worker result: %v\n%s", err, output)
			}
			raw, err := os.ReadFile(receipt)
			if err != nil {
				t.Fatal(err)
			}
			fields := strings.Split(strings.TrimSpace(string(raw)), "\n")
			if len(fields) != 3 || !strings.HasPrefix(filepath.Base(fields[0]), "er-") {
				t.Fatalf("invalid worker receipt: %q", raw)
			}
			for _, field := range fields[1:] {
				pid, err := strconv.Atoi(field)
				if err != nil || pid <= 1 {
					t.Fatalf("invalid process id: %q", field)
				}
				if err := syscall.Kill(pid, 0); err != syscall.ESRCH {
					t.Errorf("worker left process %d: %v", pid, err)
				}
			}
			entries, err := os.ReadDir(base)
			if err != nil || len(entries) != 1 || entries[0].Name() != "receipt" {
				t.Errorf("unexpected contents after cleanup: %v (%v)", entries, err)
			}
			if _, err := os.Stat(fields[0]); !os.IsNotExist(err) {
				t.Errorf("worker left er-* directory %s: %v", fields[0], err)
			}
		})
	}
}

func startRoomBeforeFailure(t *testing.T, mode string) {
	t.Helper()
	dir, err := os.MkdirTemp("", "er-")
	if err != nil {
		t.Fatal(err)
	}
	state := filepath.Join(dir, "room")
	// Pre-create the certificate and access key so directory fsync faults begin after first boot.
	if err := privateDir(state); err != nil {
		t.Fatal(err)
	}
	if _, err := certificate(state); err != nil {
		t.Fatal(err)
	}
	if _, err := accessKey(state); err != nil {
		t.Fatal(err)
	}
	logPath := filepath.Join(dir, "serve.log")
	log, err := os.Create(logPath)
	if err != nil {
		t.Fatal(err)
	}
	defer log.Close()
	args := []string{os.Args[0], "-test.run=^TestRoomWorkspaceCleanup$"}
	trace := "0"
	if strace, err := exec.LookPath("strace"); err == nil {
		trace = "1"
		args = append([]string{strace, "-f", "-e", "trace=fsync", "-e", "inject=fsync:error=EIO", "-P", state, "-o", filepath.Join(dir, "trace")}, args...)
	}
	child := exec.Command(args[0], args[1:]...)
	child.Env = append(os.Environ(), "EARPH_ROOM_CLEANUP_CASE=serve", "EARPH_ROOM_CLEANUP_STATE="+state,
		"EARPH_ROOM_CLEANUP_TRACE="+trace, "EARPH_ENGINE="+filepath.Join(dir, "absent-engine"), "EARPH_BIN="+filepath.Join(dir, "absent-cli"))
	child.Stdout, child.Stderr = log, log
	if err := child.Start(); err != nil {
		t.Fatal(err)
	}
	for deadline := time.Now().Add(5 * time.Second); time.Now().Before(deadline); time.Sleep(10 * time.Millisecond) {
		output, err := os.ReadFile(logPath)
		if err != nil {
			t.Fatal(err)
		}
		if !bytes.Contains(output, []byte("Earph Room listening on 127.0.0.1:")) {
			continue
		}
		var pid int
		if _, err := fmt.Sscanf(string(output), "room-pid=%d", &pid); err != nil {
			t.Fatal(err)
		}
		receipt := fmt.Sprintf("%s\n%d\n%d\n", dir, child.Process.Pid, pid)
		if err := os.WriteFile(os.Getenv("EARPH_ROOM_CLEANUP_RECEIPT"), []byte(receipt), 0600); err != nil {
			t.Fatal(err)
		}
		if mode == "panic" {
			panic("intentional room panic")
		}
		t.Fatal("intentional room failure")
	}
	output, err := os.ReadFile(logPath)
	t.Fatalf("room did not listen: %s (%v)", output, err)
}
