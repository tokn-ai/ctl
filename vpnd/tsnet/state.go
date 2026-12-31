package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"maps"
	"os"
	"path/filepath"
	"strings"
	"sync"

	"tailscale.com/ipn"
	"tailscale.com/ipn/store"
	"tailscale.com/types/logger"
)

func stateStore(path string) (ipn.StateStore, error) {
	volume := strings.ToLower(filepath.VolumeName(path))
	if !strings.HasPrefix(volume, `\\wsl.localhost\`) && !strings.HasPrefix(volume, `\\wsl$\`) {
		return store.NewFileStore(logger.Discard, path)
	}
	// A Windows process can use a profile on a WSL share. ReplaceFileW,
	// which FileStore uses to preserve NTFS ACLs, is unsupported there.
	// Keep FileStore's JSON format and use a same-directory rename.
	s := &wslStore{path: path, entries: make(map[ipn.StateKey][]byte)}
	data, err := os.ReadFile(path)
	if errors.Is(err, os.ErrNotExist) {
		return s, os.MkdirAll(filepath.Dir(path), 0700)
	}
	if err != nil {
		return nil, err
	}
	if len(data) != 0 {
		if err := json.Unmarshal(data, &s.entries); err != nil || s.entries == nil {
			return nil, errors.New("invalid Tailscale state")
		}
	}
	return s, nil
}

type wslStore struct {
	mu      sync.Mutex
	path    string
	entries map[ipn.StateKey][]byte
}

func (s *wslStore) ReadState(id ipn.StateKey) ([]byte, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	v, ok := s.entries[id]
	if !ok {
		return nil, ipn.ErrStateNotExist
	}
	return bytes.Clone(v), nil
}

func (s *wslStore) WriteState(id ipn.StateKey, v []byte) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	next := maps.Clone(s.entries)
	if v == nil {
		delete(next, id)
	} else {
		next[id] = bytes.Clone(v)
	}
	data, err := json.Marshal(next)
	if err != nil {
		return err
	}
	defer clear(data)
	temp, err := os.CreateTemp(filepath.Dir(s.path), ".vpnd-state-*")
	if err != nil {
		return err
	}
	defer os.Remove(temp.Name())
	if _, err = temp.Write(data); err == nil {
		err = temp.Sync()
	}
	if err := errors.Join(err, temp.Close()); err != nil {
		return err
	}
	if err := os.Rename(temp.Name(), s.path); err != nil {
		return err
	}
	s.entries = next
	return nil
}
