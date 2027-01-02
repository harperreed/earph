// ABOUTME: Supervises one Linux Sendspin receiver and its short-lived pairing window.
// ABOUTME: Earph's native helper owns the identity and authentication records in Secret Service.
package main

import (
	"bufio"
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"log"
	"math"
	"net"
	"net/netip"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"time"
	"unicode"
)

type PlayerConfig struct {
	Name     string  `json:"name"`
	Server   string  `json:"server"`
	Output   string  `json:"output"`
	VolumeDB float64 `json:"volume_db"`
	Muted    bool    `json:"muted"`
}
type PlayerDevice struct {
	ID   string `json:"id"`
	Name string `json:"name"`
}
type PlayerState struct {
	Phase     string    `json:"phase"`
	Message   string    `json:"message"`
	Code      string    `json:"code,omitempty"`
	ExpiresAt time.Time `json:"expires_at,omitzero"`
}

// helperState says what the playback helper can take. A control sent during setup would make the helper's own
// commands stale, and the helper then exits.
type helperState int

const (
	helperAbsent helperState = iota
	helperStarting
	helperReady
)

type Player struct {
	binary, runtime string
	operations      sync.Mutex
	mu              sync.Mutex
	state           PlayerState
	gain            float64
	muted           bool
	cancel          context.CancelFunc
	done            chan struct{}
	inventory       chan struct{}
	controls        sync.Mutex // Keeps each control in order with the helper's state. Take it before mu.
	helper          helperState
}

func NewPlayer(binary, runtime string) *Player {
	return &Player{binary: binary, runtime: runtime, state: PlayerState{Phase: "idle"}, inventory: make(chan struct{}, 1)}
}

func roomAddress(value string) (string, error) {
	value = strings.TrimSpace(value)
	ip, err := netip.ParseAddr(value)
	port := uint16(8927)
	if err != nil {
		endpoint, err := netip.ParseAddrPort(value)
		if err != nil || endpoint.Port() == 0 {
			return "", errors.New("enter a numeric server IP and optional port")
		}
		ip, port = endpoint.Addr(), endpoint.Port()
	}
	ip = ip.Unmap()
	if !ip.IsGlobalUnicast() || ip.IsLoopback() || ip.Zone() != "" || netip.MustParsePrefix("100.64.0.0/10").Contains(ip) {
		return "", errors.New("choose the server’s LAN IP address")
	}
	return "ws://" + net.JoinHostPort(ip.String(), strconv.Itoa(int(port))) + "/sendspin", nil
}

func validGain(db float64) bool { return !math.IsNaN(db) && db >= -120 && db <= 0 }
func (p *Player) update(s PlayerState) {
	p.mu.Lock()
	defer p.mu.Unlock()
	if s.Phase != p.state.Phase || s.Message != p.state.Message {
		log.Printf("Room player %s: %s", s.Phase, s.Message)
	}
	p.state = s
}
func (p *Player) State() PlayerState {
	p.mu.Lock()
	defer p.mu.Unlock()
	s := p.state
	if s.Code != "" && !s.ExpiresAt.After(time.Now()) {
		s.Code = ""
		s.ExpiresAt = time.Time{}
	}
	return s
}
func (p *Player) command(ctx context.Context, runtime, name string, args ...string) *exec.Cmd {
	cmd := exec.CommandContext(ctx, p.binary, append([]string{"--runtime", runtime}, args...)...)
	cmd.Env = append(os.Environ(), "EARPH_SENDSPIN_NAME="+name)
	cmd.Cancel = func() error { return cmd.Process.Signal(syscall.SIGTERM) }
	cmd.WaitDelay = 15 * time.Second
	return cmd
}

func (p *Player) Outputs(ctx context.Context) ([]PlayerDevice, error) {
	// Enumeration can briefly host its own Engine. Keep it away from a starting playback owner.
	select {
	case p.inventory <- struct{}{}:
		defer func() { <-p.inventory }()
	case <-ctx.Done():
		return nil, ctx.Err()
	}
	ctx, cancel := context.WithTimeout(ctx, 15*time.Second)
	defer cancel()
	dir := filepath.Join(filepath.Dir(p.runtime), "outputs")
	data, err := p.command(ctx, dir, "", "devices", "--json").Output()
	if err != nil {
		return nil, nativeError("list audio outputs", err)
	}
	var devices []struct {
		Endpoint, Description string
		DisplayName           string `json:"display_name"`
		Selection             json.RawMessage
	}
	if err := json.Unmarshal(data, &devices); err != nil {
		return nil, errors.New("could not read Earph’s audio output list")
	}
	out := []PlayerDevice{}
	for _, d := range devices {
		if len(d.Selection) == 0 || string(d.Selection) == "null" {
			continue
		}
		name := d.DisplayName
		if name == "" {
			name, _, _ = strings.Cut(d.Description, "\n")
		}
		if name == "" {
			name = d.Endpoint
		}
		out = append(out, PlayerDevice{ID: d.Endpoint, Name: name})
	}
	return out, nil
}

var errOutputMissing = errors.New("the selected output is unavailable; reconnect it or choose another")

func (p *Player) requireOutput(ctx context.Context, id string) error {
	devices, err := p.Outputs(ctx)
	if err != nil {
		return err
	}
	for _, device := range devices {
		if device.ID == id {
			return nil
		}
	}
	return errOutputMissing
}

// awaitOutput waits until the selected output is listed. It returns false when the player stops first.
func (p *Player) awaitOutput(ctx context.Context, id string) bool {
	for ctx.Err() == nil {
		err := p.requireOutput(ctx, id)
		if err == nil {
			return true
		}
		if ctx.Err() != nil {
			return false
		}
		p.update(PlayerState{Phase: "retrying", Message: err.Error()})
		select {
		case <-ctx.Done():
		case <-time.After(5 * time.Second):
		}
	}
	return false
}

func nativeError(action string, err error) error {
	var failed *exec.ExitError
	if errors.As(err, &failed) {
		message, _, _ := strings.Cut(strings.TrimSpace(string(failed.Stderr)), "\n")
		if message != "" {
			return fmt.Errorf("%s: %s", action, strings.TrimPrefix(message, "earph: "))
		}
	}
	return fmt.Errorf("%s: %w", action, err)
}
func (p *Player) control(ctx context.Context, args ...string) error {
	ctx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	_, err := p.command(ctx, p.runtime, "", args...).Output()
	if err != nil {
		return nativeError("update running player", err)
	}
	return nil
}
func nativeVolume(db float64) string { return strconv.FormatFloat(db, 'f', 3, 64) }

// SetVolume reports whether a running helper took the level. Otherwise the next ready helper takes it.
func (p *Player) SetVolume(ctx context.Context, db float64) (bool, error) {
	if !validGain(db) {
		return false, errors.New("volume must be between -120 and 0 dB")
	}
	p.controls.Lock()
	defer p.controls.Unlock()
	live := p.helper == helperReady
	if live {
		if err := p.control(ctx, "volume", nativeVolume(db)); err != nil {
			return false, err
		}
	}
	p.mu.Lock()
	p.gain = db
	p.mu.Unlock()
	return live, nil
}
func muteCommand(muted bool) string {
	if muted {
		return "mute"
	}
	return "unmute"
}

// SetMuted reports whether a running helper took the change, as SetVolume does.
func (p *Player) SetMuted(ctx context.Context, muted bool) (bool, error) {
	p.controls.Lock()
	defer p.controls.Unlock()
	live := p.helper == helperReady
	if live {
		if err := p.control(ctx, muteCommand(muted)); err != nil {
			return false, err
		}
	}
	p.mu.Lock()
	p.muted = muted
	p.mu.Unlock()
	return live, nil
}

// launch returns the controls that a new helper starts with.
func (p *Player) launch() (gain float64, muted bool) {
	p.controls.Lock()
	defer p.controls.Unlock()
	p.helper = helperStarting
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.gain, p.muted
}

// ready gives the helper every control that changed since its launch, then opens it to direct controls.
func (p *Player) ready(ctx context.Context, gain float64, muted bool) error {
	p.controls.Lock()
	defer p.controls.Unlock()
	if p.helper == helperReady {
		return nil
	}
	p.mu.Lock()
	wantedGain, wantedMute := p.gain, p.muted
	p.mu.Unlock()
	if wantedGain != gain {
		if err := p.control(ctx, "volume", nativeVolume(wantedGain)); err != nil {
			return err
		}
	}
	if wantedMute != muted {
		if err := p.control(ctx, muteCommand(wantedMute)); err != nil {
			return err
		}
	}
	p.helper = helperReady
	return nil
}
func (p *Player) helperGone() {
	p.controls.Lock()
	defer p.controls.Unlock()
	p.helper = helperAbsent
}
func (p *Player) Stop() {
	p.operations.Lock()
	defer p.operations.Unlock()
	p.stop()
}
func (p *Player) stop() {
	if p.cancel != nil {
		p.cancel()
		<-p.done
		p.cancel = nil
	}
	p.update(PlayerState{Phase: "idle"})
}
func (p *Player) Join(cfg PlayerConfig) error    { return p.start(cfg, false, false) }
func (p *Player) Connect(cfg PlayerConfig) error { return p.start(cfg, true, false) }
func (p *Player) Pair(cfg PlayerConfig) error    { return p.start(cfg, true, true) }

func (p *Player) start(cfg PlayerConfig, allowPair, forcePair bool) error {
	address, err := roomAddress(cfg.Server)
	if err != nil {
		return err
	}
	cfg.Name = strings.TrimSpace(cfg.Name)
	if cfg.Name == "" || len(cfg.Name) > 96 || strings.IndexFunc(cfg.Name, unicode.IsControl) >= 0 {
		return errors.New("enter a room name up to 96 bytes")
	}
	if cfg.Output == "" || len(cfg.Output) > 255 || strings.IndexFunc(cfg.Output, unicode.IsControl) >= 0 {
		return errors.New("choose an audio output")
	}
	if !validGain(cfg.VolumeDB) {
		return errors.New("volume must be between -120 and 0 dB")
	}
	p.operations.Lock()
	defer p.operations.Unlock()
	replacing := p.cancel != nil
	checked := allowPair || replacing
	if checked {
		if err := p.requireOutput(context.Background(), cfg.Output); err != nil {
			return err
		}
	}
	p.stop()
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	p.cancel = cancel
	p.done = done
	p.mu.Lock()
	// A retry keeps accepted room controls, including changes whose settings write failed.
	if !replacing {
		p.gain = cfg.VolumeDB
		p.muted = cfg.Muted
	}
	p.state = PlayerState{Phase: "connecting", Message: "Checking saved pairing"}
	p.mu.Unlock()
	go func() {
		defer close(done)
		defer cancel()
		if !checked && !p.awaitOutput(ctx, cfg.Output) {
			return
		}
		if err := p.run(ctx, cfg, address, allowPair, forcePair); err != nil && ctx.Err() == nil {
			p.update(PlayerState{Phase: "error", Message: err.Error()})
		}
	}()
	return nil
}

type serverBinding struct{ Address, Key string }

func (p *Player) bindingPath() string { return filepath.Join(p.runtime, "room-server.json") }
func validServerKey(value string) bool {
	b, err := base64.RawURLEncoding.DecodeString(value)
	return err == nil && len(b) == 32
}
func (p *Player) savedKey(ctx context.Context, name, address string) (string, error) {
	data, err := p.command(ctx, p.runtime, name, "sendspin", "paired", "--json").Output()
	if err != nil {
		return "", nativeError("read saved pairing", err)
	}
	var keys []string
	if err := json.Unmarshal(data, &keys); err != nil {
		return "", errors.New("could not read the public server list")
	}
	for _, key := range keys {
		if !validServerKey(key) {
			return "", errors.New("invalid public server key in the credential store")
		}
	}
	file, err := os.ReadFile(p.bindingPath())
	if errors.Is(err, os.ErrNotExist) {
		if len(keys) == 1 {
			return keys[0], nil
		}
		return "", nil
	}
	if err != nil {
		return "", err
	}
	var binding serverBinding
	if json.Unmarshal(file, &binding) != nil || !validServerKey(binding.Key) {
		return "", errors.New("saved server information is damaged")
	}
	if binding.Address == address && slices.Contains(keys, binding.Key) {
		return binding.Key, nil
	}
	return "", nil
}

type nativeEvent struct {
	Event, Phase, Transport, End, Error, Reason, Code string
	ServerKey                                         string `json:"server_key"`
	Seconds                                           int    `json:"expires_in_seconds"`
}

// Closing the pairing input withdraws the code. Waiting for the native process lets its store settle.
func (p *Player) events(ctx context.Context, name string, args []string, receive func(nativeEvent)) error {
	op, cancel := context.WithCancel(ctx)
	defer cancel()
	cmd := p.command(op, p.runtime, name, args...)
	input, err := cmd.StdinPipe()
	if err != nil {
		return err
	}
	defer input.Close()
	reader, writer, err := os.Pipe()
	if err != nil {
		return err
	}
	defer reader.Close()
	defer writer.Close()
	cmd.Stdout = writer
	var diagnostic bytes.Buffer
	cmd.Stderr = &limitedDiagnostic{output: &diagnostic}
	if err := cmd.Start(); err != nil {
		return err
	}
	writer.Close()
	done := make(chan error, 1)
	go func() { done <- cmd.Wait() }()
	var parseErr error
	scanner := bufio.NewScanner(reader)
	for scanner.Scan() {
		var event nativeEvent
		if err := json.Unmarshal(scanner.Bytes(), &event); err != nil {
			parseErr = errors.New("unexpected native player response")
			cancel()
			break
		}
		receive(event)
	}
	if err := scanner.Err(); err != nil {
		parseErr = err
		cancel()
	}
	input.Close()
	reader.Close()
	err = <-done
	if ctx.Err() != nil {
		return ctx.Err()
	}
	if parseErr != nil {
		return parseErr
	}
	if err != nil {
		if message := strings.TrimSpace(diagnostic.String()); message != "" {
			for _, line := range strings.Split(message, "\n") {
				if strings.HasPrefix(line, "earph: ") {
					return errors.New(strings.TrimPrefix(line, "earph: "))
				}
			}
		}
		return fmt.Errorf("native player: %w", err)
	}
	return nil
}

type limitedDiagnostic struct{ output *bytes.Buffer }

func (w *limitedDiagnostic) Write(b []byte) (int, error) {
	// A long-running receiver can produce backend diagnostics indefinitely.
	if remaining := 8192 - w.output.Len(); remaining > 0 {
		w.output.Write(b[:min(remaining, len(b))])
	}
	return len(b), nil
}

func (p *Player) pair(ctx context.Context, name, address string) (string, error) {
	p.update(PlayerState{Phase: "pairing", Message: "Waiting for Music Assistant"})
	var key, reason string
	err := p.events(ctx, name, []string{"sendspin", "pair-code", "--json", "--server", address}, func(e nativeEvent) {
		switch e.Event {
		case "code":
			if e.Seconds > 0 && e.Seconds <= 120 {
				p.update(PlayerState{Phase: "pairing", Message: "Enter this code in Music Assistant", Code: e.Code, ExpiresAt: time.Now().Add(time.Duration(e.Seconds) * time.Second)})
			}
		case "clear":
			p.update(PlayerState{Phase: "pairing", Message: "Waiting for Music Assistant"})
		case "paired":
			key = e.ServerKey
		case "failed":
			reason = e.Reason
		}
	})
	if reason != "" {
		return "", fmt.Errorf("Music Assistant pairing failed (%s)", strings.ReplaceAll(reason, "_", " "))
	}
	if err != nil {
		return "", err
	}
	if !validServerKey(key) {
		return "", errors.New("Music Assistant did not confirm pairing")
	}
	data, err := json.Marshal(serverBinding{address, key})
	if err != nil {
		return "", err
	}
	if err := publishFile(p.bindingPath(), data, true); err != nil {
		return "", err
	}
	return key, nil
}
func (p *Player) run(ctx context.Context, cfg PlayerConfig, address string, allowPair, forcePair bool) error {
	key, err := p.savedKey(ctx, cfg.Name, address)
	if err != nil {
		return err
	}
	if key == "" || forcePair {
		if !allowPair {
			return errors.New("choose Join to pair this room with Music Assistant")
		}
		key, err = p.pair(ctx, cfg.Name, address)
		if err != nil {
			return err
		}
		allowPair = false
	}
	delay := time.Second
	for ctx.Err() == nil {
		p.update(PlayerState{Phase: "connecting", Message: "Connecting to Music Assistant"})
		gain, muted := p.launch()
		mute := "off"
		if muted {
			mute = "on"
		}
		args := []string{"sendspin", "--json", "--server", address, "--server-key", key, "--endpoint", cfg.Output, "--listener-mute", mute, "--volume", nativeVolume(gain)}
		var end, fault string
		var refused error
		helper, stopHelper := context.WithCancel(ctx)
		err = p.events(helper, cfg.Name, args, func(e nativeEvent) {
			// The first status follows the helper's own setup, and comes before the server can start audio.
			running := (e.Phase != "" || e.Transport != "") && e.Phase != "failed" && e.Phase != "ended"
			if running && refused == nil {
				// A helper that keeps an outdated level must not play. Start another one at the wanted level.
				if refused = p.ready(helper, gain, muted); refused != nil {
					stopHelper()
				}
			}
			if refused != nil {
				return
			}
			switch e.Phase {
			case "awaiting_stream", "streaming":
				allowPair = false
				delay = time.Second
				p.update(PlayerState{Phase: "connected", Message: "Available in Music Assistant"})
			case "reconnecting":
				p.update(PlayerState{Phase: "retrying", Message: "Reconnecting to Music Assistant"})
			case "failed":
				end = e.End
				fault = e.Error
			}
		})
		stopHelper()
		p.helperGone()
		if ctx.Err() != nil {
			return ctx.Err()
		}
		if end == "unpaired" && allowPair {
			key, err = p.pair(ctx, cfg.Name, address)
			if err != nil {
				return err
			}
			allowPair = false
			continue
		}
		if fault == "DEVICE_UNAVAILABLE" || fault == "OUTPUT_FAULT" {
			// A reconnected output resumes, as it does at boot. A fault on a listed output needs attention.
			if errors.Is(p.requireOutput(ctx, cfg.Output), errOutputMissing) {
				if !p.awaitOutput(ctx, cfg.Output) {
					return ctx.Err()
				}
				continue
			}
		}
		if refused == nil && err != nil && (fault == "AUTH_DENIED" || !slices.Contains([]string{"lost", "connect_failed", "upgrade_failed", "peer_closed", "deadline"}, end)) {
			if fault == "DEVICE_UNAVAILABLE" {
				return errOutputMissing
			}
			return err
		}
		p.update(PlayerState{Phase: "retrying", Message: "Reconnecting to Music Assistant"})
		select {
		case <-ctx.Done():
			return ctx.Err()
		case <-time.After(delay):
		}
		delay = min(30*time.Second, delay*2)
	}
	return ctx.Err()
}
