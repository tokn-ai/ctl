package main

import (
	"bytes"
	"context"
	"crypto/rand"
	"encoding/json"
	"net/http/httptest"
	"os"
	"path/filepath"
	"testing"
	"time"

	"tailscale.com/net/netns"
	"tailscale.com/tailcfg"
	"tailscale.com/tstest/integration"
	"tailscale.com/tstest/integration/testcontrol"
	"tailscale.com/types/logger"
)

func controlServer(t *testing.T) *testcontrol.Server {
	t.Helper()
	netns.SetEnabled(false)
	t.Cleanup(func() { netns.SetEnabled(true) })
	control := &testcontrol.Server{
		DERPMap:        integration.RunDERPAndSTUN(t, logger.Discard, "127.0.0.1"),
		DNSConfig:      &tailcfg.DNSConfig{Proxied: true},
		MagicDNSDomain: "vpnd-test.ts.net",
		Logf:           logger.Discard,
	}
	control.HTTPTestServer = httptest.NewUnstartedServer(control)
	control.HTTPTestServer.Start()
	t.Cleanup(control.HTTPTestServer.Close)
	return control
}

func startNode(t *testing.T, p profile) *node {
	t.Helper()
	cfg, err := json.Marshal(p)
	if err != nil {
		t.Fatal(err)
	}
	n, err := start(cfg)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { n.Close() })
	timer := time.AfterFunc(30*time.Second, n.cancel)
	defer timer.Stop()
	event, err := n.next()
	if err != nil || event.address != "ready" {
		t.Fatalf("waiting for Tailscale readiness: %v", err)
	}
	return n
}

func TestPrivateNode(t *testing.T) {
	control := controlServer(t)
	control.RequireAuthKey = "test-key"
	n := startNode(t, profile{ControlURL: control.HTTPTestServer.URL, Hostname: "vpnd", AuthKey: "test-key"})
	ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
	defer cancel()
	prefs, err := n.client.GetPrefs(ctx)
	if err != nil || prefs.RouteAll || !n.server.Ephemeral {
		t.Fatalf("unexpected default route or identity settings: %v", err)
	}
	if _, err := n.lookup("localhost"); err == nil {
		t.Fatal("host-only name resolved")
	}
}

func TestSavedNode(t *testing.T) {
	control := controlServer(t)
	p := profile{
		ControlURL: control.HTTPTestServer.URL, Hostname: "saved-node",
		AuthKey: "fixture", StateFile: filepath.Join(t.TempDir(), "vpnd.state"),
	}
	n := startNode(t, p)
	if n.server.Ephemeral {
		t.Fatal("profile with a state file registered an ephemeral node")
	}
}

func TestManagedIdentityAndDiscovery(t *testing.T) {
	control := controlServer(t)
	startNode(t, profile{ControlURL: control.HTTPTestServer.URL, Hostname: "box", AuthKey: "fixture"})
	key := make([]byte, 32)
	rand.Read(key)
	p := profile{
		ControlURL: control.HTTPTestServer.URL, Hostname: "managed",
		AuthKey: "fixture", StateFile: filepath.Join(t.TempDir(), "managed.state"), StateKey: key,
	}
	var first string
	// Scope cleanup so the first node is fully stopped before restart.
	for _, step := range []string{"enroll", "resume"} {
		if !t.Run(step, func(t *testing.T) {
			n := startNode(t, p)
			snapshot := func(kind string) (string, int) {
				t.Helper()
				r, err := request(n, "status", kind, nil)
				if err != nil {
					t.Fatal(err)
				}
				var status struct {
					Self struct{ ID, HostName string }
					Peer map[string]json.RawMessage
				}
				if err := json.Unmarshal(r.data, &status); err != nil || status.Self.HostName != "managed" || status.Self.ID == "" {
					t.Fatalf("invalid device status: %v", err)
				}
				return status.Self.ID, len(status.Peer)
			}
			id, count := snapshot("")
			if count != 0 {
				t.Fatal("passive status included peers")
			}
			if first == "" {
				first = id
			} else if first != id {
				t.Fatal("lost managed device identity on restart")
			}
			deadline := time.Now().Add(10 * time.Second)
			for {
				if _, count := snapshot("peers"); count > 0 {
					break
				}
				if time.Now().After(deadline) {
					t.Fatal("on-demand discovery did not return the other device")
				}
				time.Sleep(50 * time.Millisecond)
			}
		}) {
			return
		}
		data, err := os.ReadFile(p.StateFile)
		if err != nil || len(data) == 0 || json.Valid(data) || bytes.Contains(data, key) {
			t.Fatalf("missing or unprotected state: %v", err)
		}
		p.AuthKey = ""
	}
}
