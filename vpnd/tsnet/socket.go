package main

import (
	"context"
	"encoding/json"
	"io"
	"net"
	"net/netip"
	"time"
)

// Operations run on Go goroutines. Closing a socket interrupts outstanding
// reads and writes, including a blocked UDP receive when an association ends.
func request(resource io.Closer, method, address string, data []byte) (result, error) {
	switch method {
	case "start":
		n, err := start(data)
		return result{resource: n}, err
	case "next":
		return resource.(*node).next()
	case "status":
		n := resource.(*node)
		ctx, cancel := context.WithTimeout(n.ctx, 3*time.Second)
		defer cancel()
		status := n.client.StatusWithoutPeers
		if address == "peers" {
			status = n.client.Status
		}
		s, err := status(ctx)
		if err != nil || s.BackendState != "Running" {
			return result{}, net.ErrClosed
		}
		// Status stays inside the worker. Only the selected local fields
		// or validated peer DTOs can leave the process.
		data, err := json.Marshal(s)
		if len(data) > 32<<20 {
			return result{}, io.ErrShortBuffer
		}
		return result{data: data}, err
	case "lookup":
		return resource.(*node).lookup(address)
	case "dns":
		return resource.(*node).queryExitDNS(address, data)
	case "route":
		ip, err := netip.ParseAddr(address)
		if err != nil || !resource.(*node).permits(ip) {
			return result{}, errUnroutable
		}
		return result{}, nil
	case "connect":
		return resource.(*node).dial(address)
	case "bind":
		pc, err := resource.(*node).server.ListenPacket("udp", address)
		return result{resource: pc}, err
	case "read":
		buf := make([]byte, 16384)
		n, err := resource.(net.Conn).Read(buf)
		if err == io.EOF || n > 0 {
			err = nil
		}
		return result{data: buf[:n]}, err
	case "write":
		_, err := resource.(net.Conn).Write(data)
		return result{}, err
	case "finish":
		return result{}, resource.(interface{ CloseWrite() error }).CloseWrite()
	case "send":
		dst, err := netip.ParseAddrPort(address)
		if err != nil {
			return result{}, err
		}
		_, err = resource.(net.PacketConn).WriteTo(data, net.UDPAddrFromAddrPort(dst))
		return result{}, err
	case "receive":
		buf := make([]byte, 65535)
		n, src, err := resource.(net.PacketConn).ReadFrom(buf)
		if err != nil {
			return result{}, err
		}
		return result{address: src.String(), data: buf[:n]}, nil
	default:
		return result{}, net.ErrClosed
	}
}
