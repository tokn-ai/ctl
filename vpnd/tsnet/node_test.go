package main

import (
	"context"
	"encoding/json"
	"net/http/httptest"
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
