package main

import (
	"bytes"
	"crypto/rand"
	"errors"
	"os"
	"path/filepath"
	"testing"

	"tailscale.com/ipn"
)

func TestProtectedState(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "state")
	key := make([]byte, 32)
	rand.Read(key)
	s, err := stateStore(path, key)
	if err != nil {
		t.Fatal(err)
	}
	secret := []byte("private-machine-key")
	if err := s.WriteState("test-machine", secret); err != nil {
		t.Fatal(err)
	}
	saved, err := os.ReadFile(path)
	if err != nil || bytes.Contains(saved, []byte("test-machine")) || bytes.Contains(saved, secret) {
		t.Fatal("state was not protected")
	}
	if _, err := stateStore(path, make([]byte, 32)); err == nil {
		t.Fatal("another profile key unlocked the identity")
	}
	s, err = stateStore(path, key)
	if err != nil {
		t.Fatal(err)
	}
	v, err := s.ReadState("test-machine")
	if err != nil || !bytes.Equal(v, secret) {
		t.Fatal("machine identity did not survive restart")
	}
	if err := s.WriteState("test-machine", nil); err != nil {
		t.Fatal(err)
	}
	s, err = stateStore(path, key)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := s.ReadState("test-machine"); !errors.Is(err, ipn.ErrStateNotExist) {
		t.Fatal("deleted state was retained")
	}
	saved[len(saved)-1] ^= 1
	for _, invalid := range [][]byte{saved, nil, []byte("{}")} {
		if err := os.WriteFile(path, invalid, 0600); err != nil {
			t.Fatal(err)
		}
		if _, err := stateStore(path, key); err == nil {
			t.Fatal("accepted invalid encrypted state")
		}
	}
	if entries, err := os.ReadDir(dir); err != nil || len(entries) != 1 {
		t.Fatal("temporary state file leaked")
	}
}
