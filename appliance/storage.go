// ABOUTME: Stores room preferences and the private credentials for browser access.
// ABOUTME: Publishes complete files atomically so restarts preserve earlier choices.
package main

import (
	"crypto/rand"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
)

type settings struct {
	Player        PlayerConfig         `json:"player"`
	Wanted        bool                 `json:"wanted"`
	Presets       map[string]DSPPreset `json:"presets"`
	Selected      string               `json:"selected"`
	Bypass        bool                 `json:"bypass"`
	AppliedPreset *DSPPreset           `json:"desired_preset,omitempty"`
}

func initialSettings() settings {
	name, _ := os.Hostname()
	name, _, _ = strings.Cut(name, ".")
	if name == "" {
		name = "Listening room"
	}
	flat := DSPPreset{Name: "Flat", Bands: []EQBand{}}
	return settings{Player: PlayerConfig{Name: name, VolumeDB: -40}, Presets: map[string]DSPPreset{"Flat": flat}, Selected: "Flat", Bypass: true}
}

func privateDir(dir string) error {
	if err := os.MkdirAll(dir, 0700); err != nil {
		return err
	}
	info, err := os.Lstat(dir)
	if err != nil {
		return err
	}
	if !info.IsDir() || info.Mode().Perm()&0077 != 0 {
		return fmt.Errorf("room state must be a private directory (0700): %s", dir)
	}
	return nil
}

func publishFile(path string, data []byte, replace bool) error {
	dir := filepath.Dir(path)
	file, err := os.CreateTemp(dir, ".room-")
	if err != nil {
		return err
	}
	defer os.Remove(file.Name())
	if _, err = file.Write(data); err == nil {
		err = file.Sync()
	}
	closeErr := file.Close()
	if err != nil {
		return err
	}
	if closeErr != nil {
		return closeErr
	}
	if replace {
		err = os.Rename(file.Name(), path)
	} else {
		err = os.Link(file.Name(), path)
	}
	if err != nil {
		return err
	}
	folder, err := os.Open(dir)
	if err != nil {
		return err
	}
	defer folder.Close()
	return folder.Sync()
}

func privateFile(path string, generate func() ([]byte, error)) ([]byte, error) {
	data, err := os.ReadFile(path)
	if !errors.Is(err, os.ErrNotExist) {
		return data, err
	}
	data, err = generate()
	if err != nil {
		return nil, err
	}
	err = publishFile(path, data, false)
	if errors.Is(err, os.ErrExist) {
		return os.ReadFile(path)
	}
	return data, err
}

func accessKey(dir string) ([]byte, error) {
	key, err := privateFile(filepath.Join(dir, "access.key"), func() ([]byte, error) {
		raw := make([]byte, 32)
		if _, err := rand.Read(raw); err != nil {
			return nil, err
		}
		return []byte(base64.RawURLEncoding.EncodeToString(raw)), nil
	})
	if err != nil {
		return nil, err
	}
	raw, err := base64.RawURLEncoding.DecodeString(string(key))
	if err != nil || len(raw) != 32 {
		return nil, errors.New("room access key is damaged")
	}
	return key, nil
}

func loadSettings(dir string) (settings, error) {
	cfg := initialSettings()
	data, err := os.ReadFile(filepath.Join(dir, "room.json"))
	if errors.Is(err, os.ErrNotExist) {
		return cfg, nil
	}
	if err != nil {
		return cfg, err
	}
	if err = json.Unmarshal(data, &cfg); err != nil {
		return cfg, fmt.Errorf("read room settings: %w", err)
	}
	if cfg.Presets == nil {
		return cfg, errors.New("missing room presets")
	}
	return cfg, nil
}

func saveSettings(dir string, cfg settings) error {
	data, err := json.MarshalIndent(cfg, "", "  ")
	if err != nil {
		return err
	}
	return publishFile(filepath.Join(dir, "room.json"), data, true)
}
