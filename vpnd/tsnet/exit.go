package main

import (
	"context"
	"errors"
	"net"
	"net/netip"
	"slices"
	"strings"
	"time"

	"tailscale.com/ipn"
	"tailscale.com/ipn/ipnstate"
	"tailscale.com/net/dns/resolver"
	"tailscale.com/net/tsdial"
	"tailscale.com/tailcfg"
	"tailscale.com/tsnet"
	"tailscale.com/types/dnstype"
	"tailscale.com/types/logger"
	"tailscale.com/util/dnsname"
)

// Match tailscale set's IP and MagicDNS selection rules. Pin the stable
// identity from the same status snapshot, so an IP reassignment cannot
// silently select a different machine.
func selectExitNode(selector string, st *ipnstate.Status) (tailcfg.StableNodeID, error) {
	var p ipn.Prefs
	if err := p.SetExitNodeIP(selector, st); err != nil {
		return "", errors.Join(diagnostic("invalid Tailscale exit_node. Choose an approved exit node by MagicDNS name or Tailscale IP"), err)
	}
	for _, peer := range st.Peer {
		if peer.ExitNodeOption && slices.Contains(peer.TailscaleIPs, p.ExitNodeIP) && !peer.ID.IsZero() {
			return peer.ID, nil
		}
	}
	return "", diagnostic("Tailscale exit_node is unavailable")
}

func (n *node) configureRoutes() error {
	// Always replace the entire selection, including on identity reuse.
	// Subnet acceptance is independent of both exit routes. A SOCKS
	// client never gets a bypass onto the daemon host's LAN.
	change := &ipn.MaskedPrefs{
		Prefs:                     ipn.Prefs{RouteAll: n.acceptRoutes},
		RouteAllSet:               true,
		ExitNodeIDSet:             true,
		ExitNodeIPSet:             true,
		AutoExitNodeSet:           true,
		ExitNodeAllowLANAccessSet: true,
	}
	if n.exitNode != "" {
		if expr, ok := ipn.ParseAutoExitNodeString(n.exitNode); ok {
			if expr != ipn.AnyExitNode {
				return diagnostic("unsupported Tailscale exit_node. Use auto:any for automatic selection")
			}
			change.AutoExitNode = expr
		} else {
			st, err := n.client.Status(n.ctx)
			if err != nil {
				return errors.Join(diagnostic("cannot read Tailscale exit nodes"), err)
			}
			change.ExitNodeID, err = selectExitNode(n.exitNode, st)
			if err != nil {
				return err
			}
		}
	}
	prefs, err := n.client.EditPrefs(n.ctx, change)
	if err != nil {
		return errors.Join(diagnostic("cannot configure Tailscale routes or exit node"), err)
	}
	if prefs.AutoExitNode != change.AutoExitNode || (!change.AutoExitNode.IsSet() && prefs.ExitNodeID != change.ExitNodeID) {
		return diagnostic("Tailscale policy prevented the requested exit node selection")
	}
	if n.exitNode == "" {
		return nil
	}

	// Automatic selection can take until the first netcheck report.
	// Only announce SOCKS readiness once the exit routes are installed.
	const unavailable = diagnostic("Tailscale exit node unavailable. Check that an approved exit node is online")
	ctx, cancel := context.WithTimeout(n.ctx, 15*time.Second)
	defer cancel()
	tick := time.NewTicker(100 * time.Millisecond)
	defer tick.Stop()
	for {
		if n.canRouteDefaults() {
			// Accepted subnets such as 0.0.0.0/1 and ::/1 can cover both
			// probes while auto:any is still waiting for a recommendation.
			// Only a real peer produces an ExitNodeStatus.
			st, err := n.client.StatusWithoutPeers(ctx)
			if err != nil {
				return errors.Join(unavailable, err)
			}
			if st.ExitNodeStatus != nil {
				return nil
			}
		}
		select {
		case <-ctx.Done():
			return unavailable
		case <-tick.C:
		}
	}
}

// Check both address families without sending any probes.
func (n *node) canRouteDefaults() bool {
	return n.permits(netip.IPv4Unspecified()) && n.permits(netip.IPv6Unspecified())
}

// A normal tsnet dialer can open a host socket if the selected route
// disappears during DNS forwarding. Keep the control-plane dialer separate
// and give the DNS forwarder only the userspace stack.
func newExitDNSDialer(s *tsnet.Server) *tsdial.Dialer {
	sys := s.Sys()
	stack := sys.Dialer.Get()
	d := &tsdial.Dialer{
		Logf:             logger.Discard,
		UseNetstackForIP: func(netip.Addr) bool { return true },
		NetstackDialTCP:  stack.NetstackDialTCP,
		NetstackDialUDP:  stack.NetstackDialUDP,
	}
	d.SetNetMon(sys.NetMon.Get())
	d.SetSystemDialer(func(context.Context, string, string) (net.Conn, error) { return nil, errUnroutable })
	d.SetUserDialResolver(rejectHostLookup)
	return d
}

// Forward only to tsnet's current upstreams for this name. They include
// the exit peer's DNS proxy and any "Use with exit node" policy overrides.
// Never use Server.LookupIP's fallback to the host resolver.
func (n *node) queryExitDNS(host string, query []byte) (result, error) {
	name, err := dnsname.ToFQDN(strings.ToLower(host))
	if err != nil || n.exitDNS == nil || !n.canRouteDefaults() {
		return result{}, errUnroutable
	}
	sys := n.server.Sys()
	policy := sys.DNSManager.Get().Resolver()
	if !policy.HasConfiguredRouteFor(name) {
		return result{}, errUnroutable
	}
	servers := policy.GetUpstreamResolvers(name)
	if len(servers) == 0 {
		return result{}, errUnroutable
	}
	// Scope the policy snapshot to this query. Concurrent split-DNS
	// lookups must not change each other's forwarding destinations.
	r := resolver.New(logger.Discard, nil, n.exitDNS, sys.HealthTracker.Get(), sys.ControlKnobs())
	defer r.Close()
	if err := r.SetConfig(resolver.Config{
		AcceptDNS: true,
		Routes:    map[dnsname.FQDN][]*dnstype.Resolver{name: servers},
	}); err != nil {
		return result{}, err
	}
	reply, err := r.Query(n.ctx, query, "tcp", netip.AddrPort{})
	if err != nil {
		return result{}, err
	}
	return result{data: reply.Bs}, nil
}
