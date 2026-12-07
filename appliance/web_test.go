// ABOUTME: Exercises phone access and saved room settings over a real HTTPS listener.
// ABOUTME: Verifies pairing details stay private and cross-site changes are rejected.
package main

import (
	"bytes"
	"encoding/json"
	"io"
	"net/http"
	"net/http/cookiejar"
	"net/http/httptest"
	"os"
	"path/filepath"
	"testing"
)

func TestPhoneAccessAndSavedPreset(t *testing.T) {
	dir := t.TempDir()
	if err := os.Chmod(dir, 0700); err != nil {
		t.Fatal(err)
	}
	r, err := openRoom(dir, "/usr/bin/false")
	if err != nil {
		t.Fatal(err)
	}
	ts := httptest.NewTLSServer(r.handler())
	defer ts.Close()
	client := ts.Client()
	client.Jar, _ = cookiejar.New(nil)
	request := func(method, path, origin string, body any, want int) []byte {
		t.Helper()
		payload, _ := json.Marshal(body)
		req, _ := http.NewRequest(method, ts.URL+path, bytes.NewReader(payload))
		if method == "POST" {
			req.Header.Set("Content-Type", "application/json")
			req.Header.Set("Origin", origin)
		}
		res, err := client.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		defer res.Body.Close()
		data, _ := io.ReadAll(res.Body)
		if res.StatusCode != want {
			t.Fatalf("%s %s: got %d, want %d: %s", method, path, res.StatusCode, want, data)
		}
		return data
	}
	request("GET", "/api/room", "", nil, 401)
	request("POST", "/api/login", ts.URL, map[string]string{"key": "invalid"}, 401)
	key, err := os.ReadFile(filepath.Join(dir, "access.key"))
	if err != nil {
		t.Fatal(err)
	}
	request("POST", "/api/login", ts.URL, map[string]string{"key": string(key)}, 200)
	request("GET", "/api/room", "", nil, 200)
	preset := map[string]any{"name": "Evening", "preamp_db": -4, "bands": []any{map[string]any{"frequency_hz": 125, "gain_db": -2, "q": 1}}}
	request("POST", "/api/presets", "https://elsewhere.invalid", preset, 403)
	request("POST", "/api/presets", ts.URL, preset, 200)
	reopened, err := openRoom(dir, "/usr/bin/false")
	if err != nil {
		t.Fatal(err)
	}
	if _, ok := reopened.config.Presets["Evening"]; !ok {
		t.Fatal("preset lost after reopen")
	}
	info, err := os.Stat(filepath.Join(dir, "room.json"))
	if err != nil || info.Mode().Perm() != 0600 {
		t.Fatal("room settings must be private")
	}
}

func TestCoverQueryOnlyOmitsScopeForAnUnscopedURL(t *testing.T) {
	for _, query := range []string{"id=1&scope=", "id=1&scope", "id=1&scope=%ZZ", "id=1&scope=a&scope=b", "scope=a", "id=0"} {
		if _, _, ok := coverQuery(query); ok {
			t.Errorf("accepted invalid cover query %q", query)
		}
	}
	for query, want := range map[string]string{"id=1": "", "id=1&scope=abc": "abc"} {
		if id, scope, ok := coverQuery(query); !ok || id != 1 || scope != want {
			t.Errorf("coverQuery(%q) = %d, %q, %v", query, id, scope, ok)
		}
	}
}
