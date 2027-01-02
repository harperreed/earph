// ABOUTME: Serves the phone interface and authenticated room operations.
// ABOUTME: Keeps browser sessions independent of the native player's lifetime.
package main

import (
	"context"
	"crypto/hmac"
	"crypto/sha256"
	"crypto/subtle"
	"embed"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"maps"
	"mime"
	"net/http"
	"net/url"
	"path/filepath"
	"strconv"
	"strings"
	"sync"
	"time"
)

//go:embed web
var assets embed.FS

type room struct {
	dir, runtime          string
	key                   []byte
	player                *Player
	commands              sync.Mutex
	connectionSavePending bool // A failed Join, Pair or Leave may already have replaced room.json.
	mu                    sync.RWMutex
	config                settings
	listening             ListeningObservation
	listeningRevision     uint64 // Changes when a command outdates every read still in flight.
	sound                 soundStatus
	attempted             string // The stream that last received the chosen sound.
}

// soundStatus names what became of the chosen sound. Clients read State; Message is for people.
type soundStatus struct{ State, Message string }

var soundSaved = soundStatus{"saved", "Saved for the next stream."}

func openRoom(dir, binary string) (*room, error) {
	if err := privateDir(dir); err != nil {
		return nil, err
	}
	cfg, err := loadSettings(dir)
	if err != nil {
		return nil, err
	}
	key, err := accessKey(dir)
	if err != nil {
		return nil, err
	}
	runtime := filepath.Join(dir, "engine")
	return &room{dir: dir, runtime: runtime, key: key, player: NewPlayer(binary, runtime), config: cfg}, nil
}

func (r *room) snapshot() settings {
	r.mu.RLock()
	defer r.mu.RUnlock()
	cfg := r.config
	cfg.Presets = maps.Clone(cfg.Presets)
	return cfg
}

func (r *room) save(cfg settings) error {
	if err := saveSettings(r.dir, cfg); err != nil {
		return fmt.Errorf("could not save room settings: %w", err)
	}
	r.mu.Lock()
	defer r.mu.Unlock()
	r.config = cfg
	r.connectionSavePending = false
	return nil
}

const cookieName = "__Host-earph-room"

func (r *room) session(expiry string) string {
	h := hmac.New(sha256.New, r.key)
	fmt.Fprint(h, "browser-session/", expiry)
	return expiry + "." + base64.RawURLEncoding.EncodeToString(h.Sum(nil))
}

func (r *room) authenticated(req *http.Request) bool {
	cookie, err := req.Cookie(cookieName)
	if err != nil {
		return false
	}
	exp, _, ok := strings.Cut(cookie.Value, ".")
	if !ok {
		return false
	}
	sec, err := strconv.ParseInt(exp, 10, 64)
	return err == nil && sec > time.Now().Unix() && hmac.Equal([]byte(r.session(exp)), []byte(cookie.Value))
}

func reply(w http.ResponseWriter, code int, data any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(code)
	_ = json.NewEncoder(w).Encode(data)
}
func reject(w http.ResponseWriter, code int, msg string) {
	reply(w, code, map[string]string{"error": msg})
}

func decode(w http.ResponseWriter, req *http.Request, v any) bool {
	d := json.NewDecoder(http.MaxBytesReader(w, req.Body, 16<<10))
	d.DisallowUnknownFields()
	if err := d.Decode(v); err != nil || d.Decode(&struct{}{}) != io.EOF {
		reject(w, 400, "Check the fields and try again.")
		return false
	}
	return true
}

func coverQuery(raw string) (uint64, string, bool) {
	query, err := url.ParseQuery(raw)
	if err != nil {
		return 0, "", false
	}
	if scopes, supplied := query["scope"]; supplied && (len(scopes) != 1 || scopes[0] == "") {
		return 0, "", false
	}
	id, err := strconv.ParseUint(query.Get("id"), 10, 64)
	return id, query.Get("scope"), err == nil && id != 0
}

func (r *room) handler() http.Handler {
	files, _ := fs.Sub(assets, "web")
	static := http.FileServer(http.FS(files))
	mux := http.NewServeMux()
	mux.Handle("GET /", static)
	mux.HandleFunc("POST /api/login", func(w http.ResponseWriter, req *http.Request) {
		var body struct {
			Key string `json:"key"`
		}
		if !decode(w, req, &body) {
			return
		}
		if subtle.ConstantTimeCompare([]byte(body.Key), r.key) != 1 {
			reject(w, 401, "Use the access link printed by this room.")
			return
		}
		expiry := time.Now().Add(30 * 24 * time.Hour)
		http.SetCookie(w, &http.Cookie{Name: cookieName, Value: r.session(strconv.FormatInt(expiry.Unix(), 10)), Expires: expiry, Path: "/", HttpOnly: true, Secure: true, SameSite: http.SameSiteStrictMode})
		reply(w, 200, true)
	})
	mux.HandleFunc("GET /api/room", func(w http.ResponseWriter, req *http.Request) {
		r.mu.RLock()
		defer r.mu.RUnlock()
		reply(w, 200, map[string]any{"settings": r.config, "player": r.player.State(), "listening": r.listening, "sound_message": r.sound.Message, "sound_state": r.sound.State})
	})
	mux.HandleFunc("GET /api/outputs", func(w http.ResponseWriter, req *http.Request) {
		ctx, cancel := context.WithTimeout(req.Context(), 4*time.Second)
		defer cancel()
		outputs, err := r.player.Outputs(ctx)
		if err != nil {
			reject(w, 503, "Could not list audio outputs. Check the DAC and refresh.")
			return
		}
		reply(w, 200, outputs)
	})
	mux.HandleFunc("GET /api/cover", func(w http.ResponseWriter, req *http.Request) {
		id, scope, ok := coverQuery(req.URL.RawQuery)
		r.mu.RLock()
		current := r.listening.CoverID
		r.mu.RUnlock()
		if !ok || id != current {
			http.NotFound(w, req)
			return
		}
		data, err := ReadCover(req.Context(), r.runtime, id, scope)
		if err != nil {
			http.NotFound(w, req)
			return
		}
		w.Header().Set("Content-Type", "image/png")
		_, _ = w.Write(data)
	})
	mux.HandleFunc("POST /api/{action}", r.mutate)
	return http.HandlerFunc(func(w http.ResponseWriter, req *http.Request) {
		w.Header().Set("Content-Security-Policy", "default-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'")
		w.Header().Set("X-Content-Type-Options", "nosniff")
		w.Header().Set("Referrer-Policy", "no-referrer")
		w.Header().Set("Cache-Control", "no-store")
		if strings.HasPrefix(req.URL.Path, "/api/") {
			if req.Method == http.MethodPost {
				if req.Header.Get("Origin") != "https://"+req.Host {
					reject(w, 403, "Open the controls from this room’s address.")
					return
				}
				typ, _, _ := mime.ParseMediaType(req.Header.Get("Content-Type"))
				if typ != "application/json" {
					reject(w, 415, "Send a JSON request.")
					return
				}
			}
			if req.URL.Path != "/api/login" && !r.authenticated(req) {
				reject(w, 401, "Open your room access link to continue.")
				return
			}
		}
		mux.ServeHTTP(w, req)
	})
}

func (r *room) mutate(w http.ResponseWriter, req *http.Request) {
	r.commands.Lock()
	defer r.commands.Unlock()
	cfg := r.snapshot()
	ctx, cancel := context.WithTimeout(req.Context(), 15*time.Second)
	defer cancel()
	var err error
	switch req.PathValue("action") {
	case "join", "pair":
		var body struct{ Name, Server, Output string }
		if !decode(w, req, &body) {
			return
		}
		savedPlayer := cfg.Player
		cfg.Player.Name = strings.TrimSpace(body.Name)
		cfg.Player.Server = strings.TrimSpace(body.Server)
		cfg.Player.Output = body.Output
		retrying := cfg.Wanted && cfg.Player == savedPlayer && r.player.State().Phase != "idle"
		if req.PathValue("action") == "pair" {
			err = r.player.Pair(cfg.Player)
		} else {
			err = r.player.Connect(cfg.Player)
		}
		if err != nil {
			reject(w, 400, err.Error())
			return
		}
		r.forgetPlayer()
		if retrying && !r.connectionSavePending {
			break
		}
		cfg.Wanted = true
		r.connectionSavePending = true
		if err = r.save(cfg); err != nil && !retrying {
			r.player.Stop()
			r.forgetPlayer()
		}
	case "leave":
		cfg.Wanted = false
		r.connectionSavePending = true
		if err = r.save(cfg); err == nil {
			r.player.Stop()
			r.forgetPlayer()
		}
	case "volume":
		var body struct {
			DB *float64 `json:"db"`
		}
		if !decode(w, req, &body) {
			return
		}
		if body.DB == nil || *body.DB > 0 || *body.DB < -96 {
			reject(w, 400, "Choose a level between −96 and 0 dB.")
			return
		}
		live := false
		if cfg.Wanted {
			if live, err = r.player.SetVolume(ctx, *body.DB); err != nil {
				reject(w, 409, err.Error())
				return
			}
		}
		cfg.Player.VolumeDB = *body.DB
		err = r.saveGain(cfg, live, func(obs *ListeningObservation) { obs.VolumeDB = json.Number(nativeVolume(*body.DB)) })
	case "mute":
		var body struct {
			Muted *bool `json:"muted"`
		}
		if !decode(w, req, &body) {
			return
		}
		if body.Muted == nil {
			reject(w, 400, "Choose mute or unmute.")
			return
		}
		live := false
		if cfg.Wanted {
			if live, err = r.player.SetMuted(ctx, *body.Muted); err != nil {
				reject(w, 409, err.Error())
				return
			}
		}
		cfg.Player.Muted = *body.Muted
		err = r.saveGain(cfg, live, func(obs *ListeningObservation) { obs.ListenerMuted = body.Muted })
	case "presets":
		var preset DSPPreset
		if !decode(w, req, &preset) {
			return
		}
		if err = ValidateDSP(preset); err != nil {
			reject(w, 400, err.Error())
			return
		}
		if _, ok := cfg.Presets[preset.Name]; !ok && len(cfg.Presets) >= 48 {
			reject(w, 400, "This room already has 48 presets.")
			return
		}
		cfg.Presets[preset.Name] = preset
		err = r.save(cfg)
	case "sound":
		var body struct {
			Preset string
			Bypass bool
		}
		if !decode(w, req, &body) {
			return
		}
		preset, ok := cfg.Presets[body.Preset]
		if !ok {
			reject(w, 400, "Choose a saved preset.")
			return
		}
		cfg.Selected = preset.Name
		cfg.Bypass = body.Bypass
		cfg.AppliedPreset = &preset
		if err = r.save(cfg); err == nil {
			r.mu.Lock()
			r.attempted = ""
			r.sound = soundSaved
			r.mu.Unlock()
			r.apply(ctx, cfg)
		}
	default:
		reject(w, 404, "Unknown room control.")
		return
	}
	if err != nil {
		reject(w, 503, err.Error())
		return
	}
	reply(w, 200, true)
}

// forgetPlayer drops everything known about a player. Call it once that player has stopped or been replaced,
// so that no read which could still have heard it is published.
func (r *room) forgetPlayer() {
	r.mu.Lock()
	defer r.mu.Unlock()
	r.listening = ListeningObservation{}
	r.attempted, r.sound = "", soundStatus{}
	r.listeningRevision++
}

// saveGain keeps a control for restart. A live control also outdates every read still in flight.
func (r *room) saveGain(cfg settings, live bool, applied func(*ListeningObservation)) error {
	if live {
		r.mu.Lock()
		applied(&r.listening)
		r.listeningRevision++
		r.mu.Unlock()
	}
	err := r.save(cfg)
	if live && err != nil {
		return fmt.Errorf("Control applied. Could not confirm this setting was saved for restart: %w", err)
	}
	if cfg.Wanted && err != nil {
		return fmt.Errorf("This control takes effect at the next connection. Could not confirm this setting was saved for restart: %w", err)
	}
	return err
}

func (r *room) apply(ctx context.Context, cfg settings) {
	if cfg.AppliedPreset == nil || !cfg.Wanted {
		return
	}
	r.mu.Lock()
	id := r.listening.StreamID
	if id == "" || r.attempted == id {
		r.mu.Unlock()
		return
	}
	r.attempted = id
	r.mu.Unlock()
	sound := soundStatus{"active", "Playing with " + cfg.AppliedPreset.Name + "."}
	_, err := ApplyDSP(ctx, r.runtime, *cfg.AppliedPreset, cfg.Bypass)
	switch {
	case errors.Is(err, ErrNoStream):
		sound = soundSaved
	case err != nil:
		sound = soundStatus{"failed", "Could not apply sound settings: " + err.Error()}
	case cfg.Bypass:
		sound = soundStatus{"bypassed", "EQ bypassed."}
	}
	r.mu.Lock()
	r.sound = sound
	r.mu.Unlock()
}

func (r *room) observe(ctx context.Context) {
	ticker := time.NewTicker(time.Second)
	defer ticker.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
		}
		r.refresh(ctx)
	}
}

// refresh reads the running player once and publishes what it heard.
func (r *room) refresh(ctx context.Context) {
	r.mu.RLock()
	wanted, revision := r.config.Wanted, r.listeningRevision
	r.mu.RUnlock()
	if !wanted {
		return
	}
	poll, cancel := context.WithTimeout(ctx, 3*time.Second)
	obs, err := ReadListening(poll, r.runtime)
	cancel()
	if err != nil {
		obs = ListeningObservation{}
	}
	if !r.commands.TryLock() {
		return
	}
	defer r.commands.Unlock()
	cfg := r.snapshot()
	r.mu.Lock()
	// A command may have completed during the read. The next read sees its result.
	if !cfg.Wanted || revision != r.listeningRevision {
		r.mu.Unlock()
		return
	}
	r.listening = obs
	if obs.StreamID == "" {
		r.attempted = ""
		if r.sound.State != "" {
			r.sound = soundSaved
		}
	}
	r.mu.Unlock()
	apply, stop := context.WithTimeout(ctx, 8*time.Second)
	defer stop()
	r.apply(apply, cfg)
}
