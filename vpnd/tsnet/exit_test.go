package main

import (
	"io"
	"net/http"
	"net/netip"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"golang.org/x/net/dns/dnsmessage"
	"tailscale.com/ipn"
	"tailscale.com/ipn/ipnstate"
	"tailscale.com/net/tsaddr"
	"tailscale.com/tailcfg"
	"tailscale.com/tailcfg/nodecap"
	"tailscale.com/tstest/integration/testcontrol"
	"tailscale.com/types/dnstype"
	"tailscale.com/types/key"
)

func TestExitNodeSelection(t *testing.T) {
	ip := netip.MustParseAddr
	st := &ipnstate.Status{
		BackendState: "Running", MagicDNSSuffix: "example.ts.net",
		TailscaleIPs: []netip.Addr{ip("100.64.0.1")},
		Peer: map[key.NodePublic]*ipnstate.PeerStatus{
			key.NewNode().Public(): {
				ID: "gateway", DNSName: "gateway.example.ts.net.", ExitNodeOption: true,
				TailscaleIPs: []netip.Addr{ip("100.64.0.2"), ip("fd7a:115c:a1e0::2")},
			},
			key.NewNode().Public(): {
				ID: "ordinary", DNSName: "ordinary.example.ts.net.",
				TailscaleIPs: []netip.Addr{ip("100.64.0.3")},
			},
		},
	}
	for _, value := range []string{"gateway", "GATEWAY.example.ts.net", "gateway.example.ts.net.", "100.64.0.2", "fd7a:115c:a1e0::2"} {
		if id, err := selectExitNode(value, st); err != nil || id != "gateway" {
			t.Errorf("selectExitNode(%q) = %q, %v", value, id, err)
		}
	}
	for _, value := range []string{"ordinary", "missing", "100.64.0.1", "100.64.0.3", "100.64.0.4"} {
		if _, err := selectExitNode(value, st); err == nil {
			t.Errorf("accepted unavailable exit node %q", value)
		}
	}
	st.Peer[key.NewNode().Public()] = &ipnstate.PeerStatus{
		ID: "duplicate", DNSName: "gateway.example.ts.net.", ExitNodeOption: true,
		TailscaleIPs: []netip.Addr{ip("100.64.0.5")},
	}
	if _, err := selectExitNode("gateway", st); err == nil {
		t.Fatal("accepted ambiguous MagicDNS name")
	}
}

func exitControl(t *testing.T) *testcontrol.Server {
	t.Helper()
	control := controlServer(t)
	control.AllOnline = true
	control.DefaultNodeCapabilities = &tailcfg.NodeCapMap{nodecap.SuggestExitNode: nil}
	return control
}

func exitGateway(t *testing.T, control *testcontrol.Server, name string) (*node, *ipnstate.PeerStatus) {
	t.Helper()
	return routedPeer(t, control, name, tsaddr.ExitRoutes())
}

func routedPeer(t *testing.T, control *testcontrol.Server, name string, routes []netip.Prefix) (*node, *ipnstate.PeerStatus) {
	t.Helper()
	peer := startNode(t, profile{ControlURL: control.HTTPTestServer.URL, Hostname: name, AuthKey: "test-key"})
	st, err := peer.client.Status(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	if _, err := peer.client.EditPrefs(t.Context(), &ipn.MaskedPrefs{
		Prefs: ipn.Prefs{AdvertiseRoutes: routes}, AdvertiseRoutesSet: true,
	}); err != nil {
		t.Fatal(err)
	}
	control.SetSubnetRoutes(st.Self.PublicKey, routes)
	return peer, st.Self
}

func TestExitNodeRoutes(t *testing.T) {
	control := exitControl(t)
	_, gateway := exitGateway(t, control, "gateway")
	p := profile{ControlURL: control.HTTPTestServer.URL, Hostname: "client", AuthKey: "fixture", ExitNode: "auto:any"}
	n := startNode(t, p)
	prefs, err := n.client.GetPrefs(t.Context())
	if err != nil || prefs.AutoExitNode != ipn.AnyExitNode || prefs.ExitNodeID != gateway.ID || prefs.RouteAll || prefs.ExitNodeAllowLANAccess {
		t.Fatalf("unexpected exit preferences: %v", err)
	}
	dst := netip.MustParseAddr("203.0.113.42")
	if !n.permits(dst) {
		t.Fatal("missing exit route")
	}
	if answer, err := n.lookup("gateway"); err != nil || len(answer.data) == 0 {
		t.Fatal("peer name did not resolve directly with an active exit node")
	}
	policy := n.server.Sys().DNSManager.Get().Resolver()
	resolvers := policy.GetUpstreamResolvers("www.example.test.")
	if len(resolvers) != 1 || !strings.HasPrefix(resolvers[0].Addr, "http://") || !strings.HasSuffix(resolvers[0].Addr, "/dns-query") {
		t.Fatalf("expected the exit gateway's DNS proxy, got %v", resolvers)
	}
	control.SetSubnetRoutes(gateway.PublicKey, nil)
	deadline := time.Now().Add(10 * time.Second)
	for n.permits(dst) && time.Now().Before(deadline) {
		time.Sleep(50 * time.Millisecond)
	}
	if n.permits(dst) || !n.permits(gateway.TailscaleIPs[0]) {
		t.Fatal("expected only peer access after withdrawing exit routes")
	}
	if _, err := n.queryExitDNS("www.example.test", nil); err != errUnroutable {
		t.Fatal("expected DNS forwarding to stop when the exit route disappeared")
	}
	_, replacement := exitGateway(t, control, "replacement")
	deadline = time.Now().Add(10 * time.Second)
	for time.Now().Before(deadline) {
		prefs, err := n.client.GetPrefs(t.Context())
		if err == nil && prefs.ExitNodeID == replacement.ID && n.permits(dst) {
			return
		}
		time.Sleep(50 * time.Millisecond)
	}
	t.Fatal("automatic selection did not follow the new recommendation")
}

// Serve split DNS through the same DNS-over-HTTP format as an exit
// gateway's PeerAPI. The test gateway never needs a host resolver.
func serveExitDNS(t *testing.T, control *testcontrol.Server, peer *node) {
	t.Helper()
	ip, _ := peer.server.TailscaleIPs()
	addr := netip.AddrPortFrom(ip, 8083).String()
	ln, err := peer.server.Listen("tcp", addr)
	if err != nil {
		t.Fatal(err)
	}
	server := &http.Server{ReadHeaderTimeout: 5 * time.Second, Handler: http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		data, err := io.ReadAll(io.LimitReader(r.Body, 4096))
		var req dnsmessage.Message
		if err != nil || r.Method != "POST" || r.URL.Path != "/dns-query" || req.Unpack(data) != nil || len(req.Questions) != 1 {
			w.WriteHeader(http.StatusBadRequest)
			return
		}
		resp := dnsmessage.Message{
			Header:    dnsmessage.Header{ID: req.ID, Response: true, RecursionAvailable: true},
			Questions: req.Questions,
		}
		q := req.Questions[0]
		var body dnsmessage.ResourceBody
		switch {
		case q.Name.String() == "www.exit.test." && q.Type == dnsmessage.TypeA:
			body = &dnsmessage.AResource{A: [4]byte{203, 0, 113, 42}}
		case q.Name.String() == "v6.exit.test." && q.Type == dnsmessage.TypeAAAA:
			body = &dnsmessage.AAAAResource{AAAA: netip.MustParseAddr("2001:db8::42").As16()}
		}
		if body != nil {
			resp.Answers = []dnsmessage.Resource{{
				Header: dnsmessage.ResourceHeader{Name: q.Name, Type: q.Type, Class: dnsmessage.ClassINET, TTL: 60},
				Body:   body,
			}}
		}
		reply, err := resp.Pack()
		if err != nil {
			w.WriteHeader(http.StatusInternalServerError)
			return
		}
		w.Header().Set("Content-Type", "application/dns-message")
		w.Write(reply)
	})}
	go server.Serve(ln)
	t.Cleanup(func() { server.Close() })
	control.SetDNSConfig(&tailcfg.DNSConfig{Proxied: true, Routes: map[string][]*dnstype.Resolver{
		"exit.test.": {{Addr: "http://" + addr + "/dns-query", UseWithExitNode: true}},
	}})
}

func TestExitNodeRequiresRecommendation(t *testing.T) {
	if os.Getenv("VPND_TEST_BINARY") == "" {
		t.Skip("run through cargo test -p vpnd --test tailscale")
	}
	control := exitControl(t)
	routedPeer(t, control, "ordinary", []netip.Prefix{netip.MustParsePrefix("0.0.0.0/1"), netip.MustParsePrefix("::/1")})
	checkStartupFailure(t, profile{
		ControlURL: control.HTTPTestServer.URL, Hostname: "client", AuthKey: "fixture",
		AcceptRoutes: true, ExitNode: "auto:any",
	}, "exit node unavailable")
}

func TestExitNodeSOCKS(t *testing.T) {
	if os.Getenv("VPND_TEST_BINARY") == "" {
		t.Skip("run through cargo test -p vpnd --test tailscale")
	}
	control := exitControl(t)
	peer, gateway := exitGateway(t, control, "gateway")
	serveExitDNS(t, control, peer)
	t.Run("unknown_gateway", func(t *testing.T) {
		checkStartupFailure(t, profile{ControlURL: control.HTTPTestServer.URL, Hostname: "client-bad", AuthKey: "fixture", ExitNode: "missing"}, "exit_node")
	})
	serveRoutedTCP(peer, "203.0.113.42:8081", "[2001:db8::42]:8081")
	p := profile{ControlURL: control.HTTPTestServer.URL, Hostname: "client", AuthKey: "fixture",
		ExitNode: "GATEWAY.vpnd-test.ts.net.", StateFile: filepath.Join(t.TempDir(), "vpnd.state")}
	var identity netip.Addr
	if !t.Run("selected", func(t *testing.T) {
		proxy := launch(t, p)
		identity = checkTCP(t, proxy, "203.0.113.42", false)
		checkTCP(t, proxy, "2001:db8::42", false)
		checkTCP(t, proxy, "www.exit.test", false)
		checkTCP(t, proxy, "v6.exit.test", false)
		socks(t, proxy, 1, "unknown.exit.test", 8081, 4)
		checkUDP(t, proxy, peer, netip.MustParseAddr("2001:db8::42"))
	}) {
		return
	}
	p.AuthKey = ""
	p.ExitNode = gateway.TailscaleIPs[0].String()
	t.Run("by_ip", func(t *testing.T) {
		if checkTCP(t, launch(t, p), "203.0.113.42", false) != identity {
			t.Fatal("identity changed")
		}
	})
	p.ExitNode = ""
	p.AcceptRoutes = true
	t.Run("cleared", func(t *testing.T) {
		proxy := launch(t, p)
		socks(t, proxy, 1, "203.0.113.42", 8081, 2)
		socks(t, proxy, 1, "2001:db8::42", 8081, 2)
		socks(t, proxy, 1, "www.exit.test", 8081, 4)
	})
}
