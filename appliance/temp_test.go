// ABOUTME: Runs standalone appliance tests inside the same owned workspace as scripts/check-room.
// ABOUTME: Gives native runtimes a short disk path for their Unix sockets.
package main

import (
	"fmt"
	"os"
	"os/exec"
	"syscall"
	"testing"
)

func TestMain(m *testing.M) {
	if exec.Command("../scripts/active_test_workspace.py").Run() != nil {
		wrapper := "../scripts/test-workspace"
		if err := syscall.Exec(wrapper, append([]string{wrapper, "--"}, os.Args...), os.Environ()); err != nil {
			fmt.Fprintln(os.Stderr, err)
			os.Exit(1)
		}
	}
	os.Exit(m.Run())
}

func roomRuntimeDir(t *testing.T) string {
	t.Helper()
	root := os.Getenv("EARPH_TEST_SOCKET_ROOT")
	if root == "" {
		t.Fatal("room tests need the short runtime directory from scripts/test-workspace")
	}
	dir, err := os.MkdirTemp(root, "r-")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if err := os.RemoveAll(dir); err != nil {
			t.Error(err)
		}
	})
	return dir
}
