package rpc

import (
	"context"
	"net"
	"net/netip"
	"strings"

	"google.golang.org/grpc/metadata"
	"google.golang.org/grpc/peer"
)

// clientIP is the address of the client of a call, for the limit of wrong invite codes. The connection's
// peer is the client — unless it is one of the reverse proxies in front of the server (trusted: the
// TRUSTED_PROXIES of the configuration; nil = any address of this host or of a private network: Envoy,
// Caddy, a Docker bridge), in which case x-forwarded-for says who called. Its entries are read from the
// right (the one the nearest proxy added) and the first one that is not itself a proxy is the client, the way
// nginx's real_ip_recursive does it. When every entry is a proxy's (with the default: a client on the LAN),
// the client is the rightmost entry: what the nearest proxy saw, which no client can make up. A client that
// talks to the server directly cannot make up an address at all: its own x-forwarded-for is never read.
// "" when nothing is known.
func clientIP(ctx context.Context, trusted []netip.Prefix) string {
	isProxy := func(a netip.Addr) bool { return proxyAddr(a, trusted) }
	var direct netip.Addr
	if p, ok := peer.FromContext(ctx); ok && p.Addr != nil {
		direct = addrOf(p.Addr.String())
	}
	if direct.IsValid() && !isProxy(direct) {
		return direct.String()
	}
	if !direct.IsValid() && trusted != nil && len(trusted) == 0 {
		return "" // no proxies trusted, and no address of the peer (a pipe): nothing is known
	}
	// A proxy (or a pipe, a unix socket: something on this host) is in front.
	md, _ := metadata.FromIncomingContext(ctx)
	var hops []netip.Addr
	for _, v := range md.Get("x-forwarded-for") {
		for _, part := range strings.Split(v, ",") {
			if a := addrOf(strings.TrimSpace(part)); a.IsValid() {
				hops = append(hops, a)
			}
		}
	}
	for i := len(hops) - 1; i >= 0; i-- {
		if !isProxy(hops[i]) {
			return hops[i].String()
		}
	}
	switch {
	case len(hops) > 0:
		return hops[len(hops)-1].String() // every hop a proxy's: what the nearest one saw
	case direct.IsValid():
		return direct.String()
	}
	return ""
}

// addrOf parses "ip", "ip:port" or "[ip]:port".
func addrOf(s string) netip.Addr {
	if ap, err := netip.ParseAddrPort(s); err == nil {
		return ap.Addr().Unmap()
	}
	if host, _, err := net.SplitHostPort(s); err == nil {
		s = host
	}
	if a, err := netip.ParseAddr(strings.Trim(s, "[]")); err == nil {
		return a.Unmap()
	}
	return netip.Addr{}
}

// proxyAddr reports an address of a trusted reverse proxy: one of trusted when it is set (empty: none), else
// loopback, private (RFC 1918, ULA), link-local or shared (100.64.0.0/10, the address space of carrier-grade
// NAT and of Tailscale).
func proxyAddr(a netip.Addr, trusted []netip.Prefix) bool {
	if trusted != nil {
		for _, p := range trusted {
			if p.Contains(a) {
				return true
			}
		}
		return false
	}
	return a.IsLoopback() || a.IsPrivate() || a.IsLinkLocalUnicast() || sharedSpace.Contains(a)
}

var sharedSpace = netip.MustParsePrefix("100.64.0.0/10")
