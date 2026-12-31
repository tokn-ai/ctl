package main

import (
	"bytes"
	"crypto/cipher"
	"crypto/rand"
	"encoding/json"
	"errors"
	"io"
	"maps"
	"os"
	"path/filepath"
	"strings"
	"sync"

	"golang.org/x/crypto/chacha20poly1305"
	"tailscale.com/ipn"
	"tailscale.com/ipn/store"
	"tailscale.com/types/logger"
)

const maxState = 4 << 20
const stateVersion = "dev.tokn-ai.ctl/tsnet/v1"

func stateStore(path string, key []byte) (ipn.StateStore, error) {
	var aead cipher.AEAD
	if key != nil {
		var err error
		aead, err = chacha20poly1305.NewX(key)
		if err != nil {
			return nil, err
		}
	}
	volume := strings.ToLower(filepath.VolumeName(path))
	if aead == nil && !strings.HasPrefix(volume, `\\wsl.localhost\`) && !strings.HasPrefix(volume, `\\wsl$\`) {
		return store.NewFileStore(logger.Discard, path)
	}
	// A Windows process can use a profile on a WSL share. ReplaceFileW,
	// which FileStore uses to preserve NTFS ACLs, is unsupported there.
	// Keep FileStore's JSON format and use a same-directory rename.
	// Managed sessions always use this atomic writer, sealing the snapshot
	// in memory before opening any temporary file.
	s := &atomicStore{path: path, aead: aead, entries: make(map[ipn.StateKey][]byte)}
	file, err := os.Open(path)
	if errors.Is(err, os.ErrNotExist) {
		return s, os.MkdirAll(filepath.Dir(path), 0700)
	}
	if err != nil {
		return nil, err
	}
	defer file.Close()
	data, err := io.ReadAll(io.LimitReader(file, maxState+1))
	if err != nil || len(data) > maxState {
		return nil, errors.New("cannot read Tailscale state")
	}
	if aead != nil {
		if len(data) < aead.NonceSize()+aead.Overhead() {
			return nil, errors.New("missing encrypted Tailscale state")
		}
		nonce := data[:aead.NonceSize()]
		data, err = aead.Open(nil, nonce, data[len(nonce):], []byte(stateVersion))
		if err != nil {
			return nil, err
		}
	}
	defer clear(data)
	if len(data) != 0 {
		if err := json.Unmarshal(data, &s.entries); err != nil || s.entries == nil {
			return nil, errors.New("invalid Tailscale state")
		}
	}
	return s, nil
}

type atomicStore struct {
	aead    cipher.AEAD
	mu      sync.Mutex
	path    string
	entries map[ipn.StateKey][]byte
}

func (s *atomicStore) ReadState(id ipn.StateKey) ([]byte, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	v, ok := s.entries[id]
	if !ok {
		return nil, ipn.ErrStateNotExist
	}
	return bytes.Clone(v), nil
}

func (s *atomicStore) WriteState(id ipn.StateKey, v []byte) error {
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
	if s.aead != nil {
		nonce := make([]byte, s.aead.NonceSize())
		rand.Read(nonce)
		data = s.aead.Seal(nonce, nonce, data, []byte(stateVersion))
	}
	if len(data) > maxState {
		return errors.New("Tailscale state exceeds size limit")
	}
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
