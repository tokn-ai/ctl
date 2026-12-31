package main

import (
	"context"
	"encoding/json"
	"errors"
	"net"
	"net/netip"
	"os"
	"slices"
	"sync"
	"time"

	"tailscale.com/client/local"
	"tailscale.com/ipn"
	"tailscale.com/ipn/store/mem"
	"tailscale.com/net/tsaddr"
	"tailscale.com/net/tsdial"
	"tailscale.com/tsnet"
	"tailscale.com/types/logger"
)

type profile struct {
	Hostname     string `json:"hostname,omitempty"`
	AuthKey      string `json:"auth_key,omitempty"`
	ControlURL   string `json:"control_url,omitempty"`
	StateFile    string `json:"state_file,omitempty"`
	StateKey     []byte `json:"state_key,omitempty"`
	AcceptRoutes bool   `json:"accept_routes"`
	ExitNode     string `json:"exit_node,omitempty"`
}

type node struct {
	server       *tsnet.Server
	client       *local.Client
	events       *local.IPNBusWatcher
	ctx          context.Context
	cancel       context.CancelFunc
	acceptRoutes bool
	exitNode     string
	exitDNS      *tsdial.Dialer
	eventMu      sync.Mutex
	ready        bool
}

// Only these fixed diagnostics may reach the CLI. Keep the underlying
// errors available to local Go tests without returning provider text.
type diagnostic string

func (d diagnostic) Error() string { return string(d) }

func start(config []byte) (*node, error) {
	var p profile
	if err := json.Unmarshal(config, &p); err != nil {
		return nil, err
	}
	clear(config)
	defer clear(p.StateKey)
	// Never let the caller's environment send credentials to a different
	// profile's control server, or redirect the configured auth key.
	if p.ControlURL == "" {
		p.ControlURL = ipn.DefaultControlURL
	}
	if p.AuthKey == "" {
		for _, name := range []string{"TS_AUTHKEY", "TS_AUTH_KEY", "TS_CLIENT_SECRET", "TS_CLIENT_ID", "TS_ID_TOKEN"} {
			if os.Getenv(name) != "" {
				return nil, diagnostic("unset Tailscale credentials in the environment and use the private profile")
			}
		}
	}

	s := &tsnet.Server{
		Hostname:   p.Hostname,
		AuthKey:    p.AuthKey,
		ControlURL: p.ControlURL,
		Ephemeral:  p.StateFile == "",
		Store:      new(mem.Store),
		Logf:       logger.Discard,
		UserLogf:   logger.Discard,
	}
	var err error
	if !s.Ephemeral {
		s.Store, err = stateStore(p.StateFile, p.StateKey)
		if err != nil {
			return nil, errors.Join(diagnostic("cannot open the private Tailscale state file"), err)
		}
	}
	// Keep ancillary tsnet files separate from both the host's tailscaled
	// state and the optional durable identity.
	s.Dir, err = os.MkdirTemp("", "vpnd-tsnet-")
	if err != nil {
		return nil, errors.Join(diagnostic("cannot create a private Tailscale working directory"), err)
	}
	client, err := s.LocalClient() // starts the embedded node
	if err != nil {
		os.RemoveAll(s.Dir)
		return nil, errors.Join(diagnostic("cannot start the Tailscale backend. Check profile credentials and state file access"), err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	events, err := client.WatchIPNBus(ctx, ipn.NotifyInitialState)
	if err != nil {
		cancel()
		s.Close()
		os.RemoveAll(s.Dir)
		return nil, errors.Join(diagnostic("cannot watch Tailscale connection status"), err)
	}
	// Keep the live MagicDNS index. Reject misses instead of passing a
	// SOCKS target to tsnet's default resolver, which can use host DNS.
	s.Sys().Dialer.Get().SetUserDialResolver(rejectHostLookup)
	n := &node{
		server: s, client: client, events: events, ctx: ctx, cancel: cancel,
		acceptRoutes: p.AcceptRoutes, exitNode: p.ExitNode,
	}
	if n.exitNode != "" {
		n.exitDNS = newExitDNSDialer(s)
	}
	return n, nil
}

func rejectHostLookup(context.Context, string, string, uint16) ([]netip.AddrPort, error) {
	return nil, errUnroutable
}

func (n *node) Close() error {
	n.cancel()
	n.events.Close()
	if n.exitDNS != nil {
		n.exitDNS.Close()
	}
	err := n.server.Close()
	os.RemoveAll(n.server.Dir)
	return err
}

// next is called by a single Rust task for the lifetime of the profile.
// A transient NeedsLogin during auth-key login does not require a prompt.
func (n *node) next() (result, error) {
	// A cancelled Rust future can leave one pending read until Close.
	n.eventMu.Lock()
	defer n.eventMu.Unlock()
	for {
		event, err := n.events.Next()
		if err != nil {
			return result{}, err
		}
		if event.ErrMessage != nil {
			return result{}, diagnostic("Tailscale reported a backend error. Check the control server and credentials")
		}
		if event.BrowseToURL != nil && *event.BrowseToURL != "" {
			return result{address: "login", data: []byte(*event.BrowseToURL)}, nil
		}
		if event.State == nil {
			continue
		}
		switch *event.State {
		case ipn.Running:
			if n.ready {
				continue
			}
			if err := n.configureRoutes(); err != nil {
				return result{}, err
			}
			v4, v6 := n.server.TailscaleIPs()
			var ips []netip.Addr
			for _, ip := range []netip.Addr{v4, v6} {
				if ip.IsValid() {
					ips = append(ips, ip)
				}
			}
			if len(ips) == 0 {
				return result{}, diagnostic("Tailscale has no assigned address")
			}
			n.ready = true
			data, err := json.Marshal(ips)
			return result{address: "ready", data: data}, err
		case ipn.Stopped, ipn.InUseOtherUser:
			return result{}, net.ErrClosed
		case ipn.NeedsLogin, ipn.NeedsMachineAuth:
			if n.ready {
				return result{}, diagnostic("Tailscale authorization expired")
			}
			if *event.State == ipn.NeedsMachineAuth {
				return result{address: "approval"}, nil
			}
		}
	}
}

var errUnroutable = errors.New("no tailnet route")

func (n *node) permits(ip netip.Addr) bool {
	if n.exitNode == "" && !n.acceptRoutes && !tsaddr.IsTailscaleIP(ip) {
		return false
	}
	return n.server.Sys().Dialer.Get().UseNetstackForIP(ip)
}

func (n *node) lookup(host string) (result, error) {
	d := n.server.Sys().Dialer.Get()
	var ips []netip.Addr
	for _, network := range []string{"tcp4", "tcp6"} {
		ap, via, err := d.UserDialPlan(n.ctx, network, net.JoinHostPort(host, "1"))
		if err == nil && via && n.permits(ap.Addr()) && !slices.Contains(ips, ap.Addr()) {
			ips = append(ips, ap.Addr())
		}
	}
	if len(ips) == 0 {
		if n.exitDNS != nil {
			return result{address: "dns"}, nil
		}
		return result{}, errUnroutable
	}
	data, err := json.Marshal(ips)
	return result{data: data}, err
}

func (n *node) dial(address string) (result, error) {
	dst, err := netip.ParseAddrPort(address)
	if err != nil || !n.permits(dst.Addr()) {
		return result{}, errUnroutable
	}
	ctx, cancel := context.WithTimeout(n.ctx, 8*time.Second)
	defer cancel()
	// Server.Dial may use a host socket if a route vanishes between the
	// check and the dial. Force the userspace stack even in that race.
	conn, err := n.server.Sys().Dialer.Get().NetstackDialTCP(ctx, dst)
	if err != nil {
		return result{}, err
	}
	return result{resource: conn, address: conn.LocalAddr().String()}, nil
}
