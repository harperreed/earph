// ABOUTME: Exercise public Room HTTPS and private owner IPC from an unprivileged ARM process.
// ABOUTME: Retain public observations and keep the disposable access link inside the guest.
package main

import (
	"bytes"
	"crypto/sha256"
	"crypto/tls"
	"crypto/x509"
	"encoding/binary"
	"encoding/json"
	"encoding/pem"
	"fmt"
	"io"
	"net/http"
	"net/http/cookiejar"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strings"
	"syscall"
	"time"
)

const addr = "127.0.0.1:8741"

var state = "/tmp/tester/room"

func check(err error) {
	if err != nil {
		panic(err)
	}
}
func assert(ok bool, msg string) {
	if !ok {
		panic(msg)
	}
}
func run(name string, args ...string) []byte {
	var errOut bytes.Buffer
	cmd := exec.Command(name, args...)
	cmd.Stderr = &errOut
	out, err := cmd.Output()
	if err != nil {
		fmt.Fprintf(os.Stderr, "failed %s %s\n", name, truncate(errOut.String(), 220))
		panic(err)
	}
	return out
}
func truncate(s string, n int) string {
	if len(s) > n {
		return s[:n]
	}
	return s
}
func access() (string, string) {
	out := run("earph-room", "access", "-state", state, "-listen", addr)
	key := regexp.MustCompile(`#key=([A-Za-z0-9_-]+)`).FindSubmatch(out)
	pin := regexp.MustCompile(`SHA-256: ([A-F0-9]{64})`).FindSubmatch(out)
	assert(len(key) == 2 && len(pin) == 2, "missing link or public certificate pin")
	return string(key[1]), strings.ToLower(string(pin[1]))
}
func clientFor(pin string) *http.Client {
	files, err := os.ReadDir(state)
	check(err)
	var pemBytes []byte
	for _, file := range files {
		b, _ := os.ReadFile(filepath.Join(state, file.Name()))
		if bytes.Contains(b, []byte("-----BEGIN CERTIFICATE-----")) {
			pemBytes = b
			break
		}
	}
	pool := x509.NewCertPool()
	for block, rest := pem.Decode(pemBytes); block != nil; block, rest = pem.Decode(rest) {
		if block.Type == "CERTIFICATE" {
			c, e := x509.ParseCertificate(block.Bytes)
			check(e)
			pool.AddCert(c)
		}
	}
	jar, _ := cookiejar.New(nil)
	return &http.Client{Jar: jar, Timeout: 10 * time.Second, Transport: &http.Transport{TLSClientConfig: &tls.Config{
		MinVersion: tls.VersionTLS12, InsecureSkipVerify: true, // The CLI provides the fingerprint of this generated guest certificate.
		VerifyConnection: func(s tls.ConnectionState) error {
			c := s.PeerCertificates[0]
			_, err := c.Verify(x509.VerifyOptions{Roots: pool})
			if err != nil {
				return err
			}
			if fmt.Sprintf("%x", sha256.Sum256(c.Raw)) != pin {
				return fmt.Errorf("guest certificate pin mismatch")
			}
			return nil
		}}}}
}
func request(c *http.Client, method, path string, body []byte) (int, []byte, error) {
	req, e := http.NewRequest(method, "https://"+addr+path, bytes.NewReader(body))
	if e != nil {
		return 0, nil, e
	}
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
		req.Header.Set("Origin", "https://"+addr)
	}
	resp, e := c.Do(req)
	if e != nil {
		return 0, nil, e
	}
	defer resp.Body.Close()
	b, e := io.ReadAll(io.LimitReader(resp.Body, 1<<20))
	return resp.StatusCode, b, e
}
func get(c *http.Client, path string, want int) []byte {
	code, b, e := request(c, "GET", path, nil)
	check(e)
	assert(code == want, fmt.Sprintf("%s returned %d", path, code))
	return b
}
func start(c *http.Client) *exec.Cmd {
	cmd := exec.Command("earph-room", "serve", "-state", state, "-listen", addr)
	cmd.Stderr = os.Stderr
	check(cmd.Start())
	end := time.Now().Add(18 * time.Second)
	for time.Now().Before(end) {
		code, b, e := request(c, "GET", "/", nil)
		if e == nil && code == 200 && bytes.Contains(bytes.ToLower(b), []byte("<!doctype html>")) {
			return cmd
		}
		time.Sleep(100 * time.Millisecond)
	}
	panic("Room did not serve its homepage")
}
func stop(cmd *exec.Cmd) { check(cmd.Process.Signal(syscall.SIGTERM)); check(cmd.Wait()) }
func main() {
	assert(os.Getuid() != 0, "receiver must run as the service user")
	check(os.MkdirAll(state, 0700))
	k, p := access()
	k2, p2 := access()
	assert(k == k2 && p == p2, "access identity changed")
	c := clientFor(p)
	svc := start(c)
	get(c, "/api/room", 401)
	input, _ := json.Marshal(map[string]string{"key": k})
	code, _, e := request(c, "POST", "/api/login", input)
	check(e)
	assert(code == 200 || code == 204, "login did not establish a session")
	var room map[string]any
	check(json.Unmarshal(get(c, "/api/room", 200), &room))
	assert(room["settings"] != nil && room["player"] != nil, "room reply omitted settings/player")
	var outputs []struct{ ID string }
	check(json.Unmarshal(get(c, "/api/outputs", 200), &outputs))
	found := false
	for _, output := range outputs {
		if output.ID == "room_capture" {
			found = true
			break
		}
	}
	assert(found, "missing private output ID")
	fmt.Printf("ROOM_HTTPS homepage=200 anonymous=401 signed_in=200 virtual_output=room_capture uid=%d\n", os.Getuid())
	stop(svc)
	svc = start(c)
	get(c, "/api/room", 200)
	stop(svc)
	fmt.Println("ROOM_RESTART saved_session=200")
	rt := "/tmp/tester/engine"
	check(os.Mkdir(rt, 0700))
	owner := exec.Command("earph-engine", "owner", "--runtime", rt)
	stdout, err := owner.StdoutPipe()
	check(err)
	owner.Stderr = os.Stderr
	check(owner.Start())
	var ready map[string]any
	check(json.NewDecoder(stdout).Decode(&ready))
	assert(ready["status"] == "owner", "owner not ready")
	var status map[string]any
	check(json.Unmarshal(run("earph", "--runtime", rt, "status", "--json"), &status))
	assert(status["transport"] == "idle" && status["error"] == nil, "unexpected initial state")
	run("earph", "--runtime", rt, "quit")
	check(owner.Wait())
	fmt.Println("ARM_OWNER idle=true quit=0")
	var wav bytes.Buffer
	n := 48000
	wav.WriteString("RIFF")
	put := func(x any) { check(binary.Write(&wav, binary.LittleEndian, x)) }
	put(uint32(36 + n*4))
	wav.WriteString("WAVEfmt ")
	put(uint32(16))
	put(uint16(1))
	put(uint16(2))
	put(uint32(48000))
	put(uint32(192000))
	put(uint16(4))
	put(uint16(16))
	wav.WriteString("data")
	put(uint32(n * 4))
	for i := 0; i < n; i++ {
		v := int16(8192)
		if i/128%2 != 0 {
			v = -v
		}
		put(v)
		put(-v)
	}
	song := "/tmp/tester/marker.wav"
	check(os.WriteFile(song, wav.Bytes(), 0600))
	run("earph", "--runtime", "/tmp/tester/play", "play", song, "--output", "room_capture", "--volume", "-24")
	pcm, e := os.ReadFile("/tmp/room.raw")
	check(e)
	assert(len(pcm)%4 == 0, "invalid captured stereo")
	var nonzero, matching int
	for i := 0; i < len(pcm); i += 4 {
		l := int16(binary.LittleEndian.Uint16(pcm[i:]))
		r := int16(binary.LittleEndian.Uint16(pcm[i+2:]))
		if l != 0 {
			nonzero++
			if l == -r {
				matching++
			}
		}
	}
	fmt.Printf("ARM_PCM frames=%d nonzero_stereo=%d opposite_channels=%d sha256=%x\n", len(pcm)/4, nonzero, matching, sha256.Sum256(pcm))
	assert(nonzero == n && matching == n && len(pcm) == n*4, "missing stereo channel signature")
	const referencePCM = "013fd9ad4cca7a2654739e94c056b9090d876cd6db30a44f9f52ced5da3ede46"
	assert(fmt.Sprintf("%x", sha256.Sum256(pcm)) == referencePCM, "capture differs from independent release run")
}
