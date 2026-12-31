package main

import (
	"bufio"
	"bytes"
	"context"
	"encoding/binary"
	"encoding/json"
	"io"
	"net"
	"net/netip"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"testing"
	"time"

	"tailscale.com/ipn"
	"tailscale.com/tailcfg"
)

func encodeProfile(t *testing.T, p profile) []byte {
	t.Helper()
	cfg, err := json.Marshal(struct {
		Provider string `json:"provider"`
		profile
	}{"tailscale", p})
	if err != nil {
		t.Fatal(err)
	}
	return cfg
}

// The Rust integration test supplies the daemon being tested. Start it with
// a private stdin profile, just like an unattended caller would.
func launch(t *testing.T, p profile) string {
	t.Helper()
	cfg := encodeProfile(t, p)
	ctx, cancel := context.WithTimeout(context.Background(), 90*time.Second)
	t.Cleanup(cancel)
	cmd := exec.CommandContext(ctx, os.Getenv("VPND_TEST_BINARY"))
	hideWindow(cmd)
	cmd.Stdin = bytes.NewReader(cfg)
	var diagnostic bytes.Buffer
	cmd.Stderr = &diagnostic
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		t.Fatal(err)
	}
	if err := cmd.Start(); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if runtime.GOOS != "windows" {
			cmd.Process.Signal(os.Interrupt)
		} else {
			cancel()
		}
		timer := time.AfterFunc(15*time.Second, cancel)
		defer timer.Stop()
		err := cmd.Wait()
		if p.AuthKey != "" && strings.Contains(diagnostic.String(), p.AuthKey) {
			t.Error("daemon echoed the auth key")
		} else if err != nil && (runtime.GOOS != "windows" || t.Failed()) {
			t.Errorf("daemon exited: %v, %s", err, diagnostic.String())
		}
	})
	line, err := bufio.NewReader(stdout).ReadString('\n')
	if err != nil {
		t.Fatal("waiting for SOCKS readiness:", err)
	}
	proxy, ok := strings.CutPrefix(strings.TrimSpace(line), "socks5h://")
	if !ok {
		t.Fatal("missing readiness line")
	}
	return proxy
}

func write(t *testing.T, w io.Writer, b []byte) {
	t.Helper()
	if _, err := w.Write(b); err != nil {
		t.Fatal(err)
	}
}

func read(t *testing.T, r io.Reader, size int) []byte {
	t.Helper()
	buf := make([]byte, size)
	if _, err := io.ReadFull(r, buf); err != nil {
		t.Fatal(err)
	}
	return buf
}

func socks(t *testing.T, proxy string, cmd byte, host string, port uint16, want byte) (*net.TCPConn, netip.AddrPort) {
	t.Helper()
	stream, err := net.DialTimeout("tcp", proxy, 5*time.Second)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { stream.Close() })
	stream.SetDeadline(time.Now().Add(25 * time.Second))
	write(t, stream, []byte{5, 1, 0})
	if !bytes.Equal(read(t, stream, 2), []byte{5, 0}) {
		t.Fatal("unexpected SOCKS greeting")
	}
	req := []byte{5, cmd, 0}
	if ip, err := netip.ParseAddr(host); err == nil {
		kind := byte(1)
		if ip.Is6() {
			kind = 4
		}
		req = append(req, kind)
		req = append(req, ip.AsSlice()...)
	} else {
		req = append(req, 3, byte(len(host)))
		req = append(req, host...)
	}
	write(t, stream, binary.BigEndian.AppendUint16(req, port))
	reply := read(t, stream, 4)
	if reply[0] != 5 || reply[1] != want {
		t.Fatalf("%s: SOCKS response %v, want code %d", host, reply, want)
	}
	n := 4
	if reply[3] == 4 {
		n = 16
	}
	ip, _ := netip.AddrFromSlice(read(t, stream, n))
	bound := netip.AddrPortFrom(ip, binary.BigEndian.Uint16(read(t, stream, 2)))
	return stream.(*net.TCPConn), bound
}

func echoAfterEOF(conn net.Conn) {
	defer conn.Close()
	conn.SetDeadline(time.Now().Add(25 * time.Second))
	if data, err := io.ReadAll(conn); err == nil {
		conn.Write(data)
	}
}

func checkTCP(t *testing.T, proxy, host string, halfClose bool) netip.Addr {
	t.Helper()
	client, bound := socks(t, proxy, 1, host, 8081, 0)
	if bound.Addr().IsLoopback() || bound.Port() == 0 {
		t.Fatal("missing in-tunnel bound address")
	}
	payload := bytes.Repeat([]byte("vpnd-tsnet"), 8192)
	write(t, client, payload)
	if halfClose {
		if err := client.CloseWrite(); err != nil {
			t.Fatal(err)
		}
	}
	if !bytes.Equal(read(t, client, len(payload)), payload) {
		t.Fatal("TCP echo mismatch")
	}
	client.Close()
	return bound.Addr()
}

func checkUDP(t *testing.T, proxy string, peer *node, ip6 netip.Addr) {
	t.Helper()
	dest := netip.AddrPortFrom(ip6, 8082)
	ln, err := peer.server.Listen("udp", dest.String())
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	control, relay := socks(t, proxy, 3, "0.0.0.0", 0, 0)
	defer control.Close()
	client, err := net.DialUDP("udp", nil, net.UDPAddrFromAddrPort(relay))
	if err != nil {
		t.Fatal(err)
	}
	defer client.Close()
	deadline := time.Now().Add(15 * time.Second)
	timer := time.AfterFunc(time.Until(deadline), func() { ln.Close() })
	defer timer.Stop()
	client.SetDeadline(deadline)
	prefix := binary.BigEndian.AppendUint16(append([]byte{0, 0, 0, 4}, ip6.AsSlice()...), dest.Port())
	packet := append(prefix, []byte("udp request")...)
	write(t, client, packet)
	buf := make([]byte, 1024)
	server, err := ln.Accept()
	if err != nil {
		t.Fatal(err)
	}
	defer server.Close()
	server.SetDeadline(deadline)
	size, err := server.Read(buf)
	if err != nil || string(buf[:size]) != "udp request" {
		t.Fatalf("UDP request: %v", err)
	}
	if _, err := server.Write([]byte("udp reply")); err != nil {
		t.Fatal(err)
	}
	size, err = client.Read(buf)
	if err != nil || !bytes.Equal(buf[:size], append(prefix, []byte("udp reply")...)) {
		t.Fatalf("UDP reply: %v", err)
	}
}

func serveRoutedTCP(peer *node, destinations ...string) {
	peer.server.RegisterFallbackTCPHandler(func(_, dst netip.AddrPort) (func(net.Conn), bool) {
		if slices.Contains(destinations, dst.String()) {
			// tsnet removes the temporary subnet address when this handler
			// returns. Stream until the client has received the full reply.
			return func(conn net.Conn) {
				defer conn.Close()
				conn.SetDeadline(time.Now().Add(25 * time.Second))
				io.Copy(conn, conn)
			}, true
		}
		return nil, false
	})
}

func TestSOCKS(t *testing.T) {
	if os.Getenv("VPND_TEST_BINARY") == "" {
		t.Skip("run through cargo test -p vpnd --test tailscale")
	}
	control := controlServer(t)
	p := profile{ControlURL: control.HTTPTestServer.URL, Hostname: "peer", AuthKey: "test-credential"}
	peer := startNode(t, p)
	route := []netip.Prefix{netip.MustParsePrefix("192.0.2.0/24")}
	status, err := peer.client.Status(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	if _, err := peer.client.EditPrefs(t.Context(), &ipn.MaskedPrefs{
		Prefs:              ipn.Prefs{AdvertiseRoutes: route},
		AdvertiseRoutesSet: true,
	}); err != nil {
		t.Fatal(err)
	}
	control.SetSubnetRoutes(status.Self.PublicKey, route)
	serveRoutedTCP(peer, "192.0.2.1:8081")
	ln, err := peer.server.Listen("tcp", ":8081")
	if err != nil {
		t.Fatal(err)
	}
	defer ln.Close()
	go func() {
		for {
			conn, err := ln.Accept()
			if err != nil {
				return
			}
			go echoAfterEOF(conn)
		}
	}()
	p.Hostname = "vpnd"
	p.StateFile = filepath.Join(t.TempDir(), "vpnd.state")
	var firstIP netip.Addr
	if !t.Run("peers", func(t *testing.T) {
		t.Setenv("TS_DEBUG_ALWAYS_USE_DERP", "false")
		proxy := launch(t, p)
		socks(t, proxy, 1, "localhost", 8081, 4)
		socks(t, proxy, 1, "192.0.2.1", 8081, 2)
		firstIP = checkTCP(t, proxy, "peer", true)
		checkTCP(t, proxy, "PEER.vpnd-test.ts.net.", true)
		_, ip6 := peer.server.TailscaleIPs()
		checkUDP(t, proxy, peer, ip6)
		// A firewall may require DERP even between two local test nodes.
		ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
		defer cancel()
		ping, err := peer.client.Ping(ctx, firstIP, tailcfg.PingDisco)
		if err == nil && ping != nil && ping.Endpoint != "" {
			t.Log("verified direct peer connection")
		} else {
			t.Log("direct path unavailable on this runner")
		}
	}) {
		return // No saved identity to resume when the first launch failed.
	}
	t.Run("resume_with_routes_over_derp", func(t *testing.T) {
		// Disable the daemon's direct UDP sockets so this transfer can
		// only succeed through the local DERP fixture.
		t.Setenv("TS_DEBUG_ALWAYS_USE_DERP", "true")
		if _, err := os.Stat(p.StateFile); err != nil {
			t.Fatal(err)
		}
		p.AuthKey = ""
		p.AcceptRoutes = true
		proxy := launch(t, p)
		if ip := checkTCP(t, proxy, "192.0.2.1", false); ip != firstIP {
			t.Fatal("lost node identity on restart")
		}
		socks(t, proxy, 1, "198.51.100.1", 8081, 2)
	})
}

func TestHeadlessLogin(t *testing.T) {
	if os.Getenv("VPND_TEST_BINARY") == "" {
		t.Skip("run through cargo test -p vpnd --test tailscale")
	}
	t.Run("interactive_login_required", func(t *testing.T) {
		control := controlServer(t)
		control.RequireAuth = true
		checkStartupFailure(t, profile{ControlURL: control.HTTPTestServer.URL}, "sign-in required")
	})
	t.Run("rejected_auth_key", func(t *testing.T) {
		control := controlServer(t)
		control.RequireAuthKey = "valid-test-key"
		checkStartupFailure(t, profile{ControlURL: control.HTTPTestServer.URL, AuthKey: "rejected-test-key"}, "credentials")
	})
}

func checkStartupFailure(t *testing.T, p profile, hint string) {
	t.Helper()
	cfg := encodeProfile(t, p)
	ctx, cancel := context.WithTimeout(t.Context(), 45*time.Second)
	defer cancel()
	cmd := exec.CommandContext(ctx, os.Getenv("VPND_TEST_BINARY"))
	hideWindow(cmd)
	cmd.Stdin = bytes.NewReader(cfg)
	var diagnostic bytes.Buffer
	cmd.Stderr = &diagnostic
	output, err := cmd.Output()
	if err == nil || ctx.Err() != nil || len(output) != 0 {
		t.Fatalf("expected a prompt failure without a SOCKS endpoint, got %v", err)
	}
	msg := diagnostic.String()
	if !strings.Contains(msg, hint) || strings.Contains(msg, "/auth/") || (p.AuthKey != "" && strings.Contains(msg, p.AuthKey)) {
		t.Fatal("expected a startup diagnostic without the private URL or auth key")
	}
}
