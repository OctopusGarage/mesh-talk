// Package main implements the opt-in, headless Mesh Talk tsnet experiment.
package main

import (
	"context"
	"crypto/sha256"
	"errors"
	"fmt"
	"net"
	"net/netip"
	"os"
	"path/filepath"
	"runtime"
	"slices"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/gofrs/flock"
	"tailscale.com/client/local"
	"tailscale.com/ipn/ipnstate"
	"tailscale.com/tailcfg"
	"tailscale.com/tsnet"
	"tailscale.com/types/logger"
)

const maxPeers = 256

var errUnavailable = errors.New("embedded peer unavailable")

// Profiles belong to this helper, never the host daemon. One writer holds
// the lock until the userspace network has finished shutting down.
func claim(dir string) (func(), error) {
	if !filepath.IsAbs(dir) {
		return nil, errors.New("absolute profile required")
	}
	if err := os.MkdirAll(dir, 0700); err != nil {
		return nil, err
	}
	info, err := os.Lstat(dir)
	if err != nil || !info.IsDir() || runtime.GOOS != "windows" && info.Mode().Perm()&0077 != 0 {
		return nil, errors.New("private directory required")
	}
	lock := flock.New(filepath.Join(dir, "node.lock"))
	if ok, err := lock.TryLock(); err != nil || !ok {
		return nil, errors.New("profile unavailable")
	}
	return func() { lock.Close() }, nil
}

type node struct {
	server *tsnet.Server
	client *local.Client
	close  func()
}

func startNode(dir, hostname, control string) (*node, error) {
	release, err := claim(dir)
	if err != nil {
		return nil, err
	}
	s := &tsnet.Server{Dir: dir, Hostname: hostname, ControlURL: control, Logf: logger.Discard, UserLogf: logger.Discard}
	closeNode := sync.OnceFunc(func() { s.Close(); release() })
	lc, err := s.LocalClient()
	if err != nil {
		closeNode()
		return nil, err
	}
	limitMeshSegments(s.Sys().Tun.Get())
	return &node{s, lc, closeNode}, nil
}

type peer struct {
	ID     string `json:"id"`
	Name   string `json:"name"`
	Online bool   `json:"online"`
}

type snapshot struct {
	Account   string       `json:"account,omitempty"`
	Scope     string       `json:"scope"`
	State     string       `json:"state"`
	ID        string       `json:"id"`
	Name      string       `json:"name"`
	IPs       []netip.Addr `json:"ips"`
	Peers     []peer       `json:"peers"`
	Truncated bool         `json:"truncated"`
	LoginURL  string       `json:"login_url,omitempty"`
}

func (n *node) status(ctx context.Context, login bool) (snapshot, error) {
	st, err := n.client.Status(ctx)
	if err != nil {
		return snapshot{}, err
	}
	out := snapshot{State: st.BackendState, Peers: []peer{}, IPs: []netip.Addr{}}
	if login {
		out.LoginURL = st.AuthURL
	}
	if st.Self == nil || st.BackendState != "Running" {
		return out, nil
	}
	out.ID = string(st.Self.ID)
	suffix := ""
	if st.CurrentTailnet != nil {
		suffix = st.CurrentTailnet.MagicDNSSuffix
	}
	key := fmt.Sprintf("%q/%q/%d/%q", n.server.ControlURL, out.ID, st.Self.UserID, suffix)
	out.Scope = fmt.Sprintf("%x", sha256.Sum256([]byte(key)))
	out.Name = st.Self.HostName
	out.Account = st.User[st.Self.UserID].LoginName
	out.IPs = append(out.IPs, st.TailscaleIPs...)
	for _, p := range st.Peer {
		if p == nil || p.ID == "" {
			continue
		}
		out.Peers = append(out.Peers, peer{string(p.ID), p.HostName, p.Online})
	}
	slices.SortFunc(out.Peers, func(a, b peer) int { return strings.Compare(a.ID, b.ID) })
	if len(out.Peers) > maxPeers {
		out.Truncated = true
		out.Peers = out.Peers[:maxPeers]
	}
	return out, nil
}

func (n *node) logout(ctx context.Context) error { return n.client.Logout(ctx) }

// A peer's home DERP region in Status is present even on a direct link.
// Only classify the response to this explicit discovery ping. Never send
// endpoints, relay names or LocalAPI error text across the control pipe.
type pathResult struct {
	Kind    string `json:"kind"`
	Latency uint32 `json:"latency_ms,omitempty"`
	Retried bool   `json:"retried,omitempty"`
}

func classifyPath(p *ipnstate.PingResult) *pathResult {
	kind := "unknown"
	switch {
	case p == nil || p.Err != "":
		return &pathResult{Kind: "unavailable"}
	case p.PeerRelay != "":
		kind = "peer_relay"
	case p.Endpoint != "":
		kind = "direct"
	case p.DERPRegionID != 0:
		kind = "derp"
	}
	result := &pathResult{Kind: kind}
	if p.LatencySeconds > 0 && p.LatencySeconds <= 3 {
		result.Latency = uint32(max(1, time.Duration(p.LatencySeconds*float64(time.Second)).Milliseconds()))
	}
	return result
}

func (n *node) probePath(parent context.Context, id string) response {
	ctx, cancel := context.WithTimeout(parent, 3*time.Second)
	defer cancel()
	st, err := n.client.Status(ctx)
	if errors.Is(ctx.Err(), context.DeadlineExceeded) {
		return response{Path: &pathResult{Kind: "status_timed_out"}}
	}
	if err != nil {
		return response{Error: "unavailable"}
	}
	addr, err := target(st, id)
	if err != nil {
		return response{Error: "unknown_peer"}
	}
	return response{Path: n.samplePath(ctx, addr.Addr())}
}

// A single lost disco pong can exhaust the entire deadline. Keep a slow
// first request eligible while trying once more against the same target.
func (n *node) samplePath(parent context.Context, ip netip.Addr) *pathResult {
	ctx, cancel := context.WithCancel(parent)
	var calls sync.WaitGroup
	defer func() {
		cancel()
		calls.Wait()
	}()
	replies := make(chan *pathResult, 2)
	ping := func() {
		pong, err := n.client.Ping(ctx, ip, tailcfg.PingDisco)
		if err != nil {
			pong = nil
		}
		replies <- classifyPath(pong)
	}
	calls.Go(ping)
	retry := time.NewTimer(time.Second)
	defer retry.Stop()
	pending := 1
	retried := false
	for ctx.Err() == nil {
		select {
		case <-ctx.Done():
		case <-retry.C:
			if ctx.Err() == nil {
				calls.Go(ping)
				retried = true
				pending++
			}
		case sample := <-replies:
			pending--
			if ctx.Err() == nil && (sample.Kind != "unavailable" || pending == 0) {
				sample.Retried = retried
				return sample
			}
		}
	}
	if errors.Is(ctx.Err(), context.DeadlineExceeded) {
		return &pathResult{Kind: "timed_out", Retried: retried}
	}
	return &pathResult{Kind: "unavailable", Retried: retried}
}

// Diagnostic probes use this port. The Mesh Talk bridge has its own fixed
// port and shares the same instance-scoped node ID lookup.
const port = 47479

func target(st *ipnstate.Status, id string) (netip.AddrPort, error) {
	if st.BackendState == "Running" && id != "" {
		for _, p := range st.Peer {
			if p == nil || string(p.ID) != id {
				continue
			}
			for _, ip := range p.TailscaleIPs {
				if ip.Is4() || ip.Is6() {
					return netip.AddrPortFrom(ip, port), nil
				}
			}
		}
	}
	return netip.AddrPort{}, errUnavailable
}

func (n *node) dial(ctx context.Context, network, id string) (net.Conn, error) {
	return n.dialPort(ctx, network, id, port)
}

func (n *node) dialPort(ctx context.Context, network, id string, dest uint16) (net.Conn, error) {
	st, err := n.client.Status(ctx)
	if err != nil {
		return nil, err
	}
	addr, err := target(st, id)
	if err != nil {
		return nil, err
	}
	addr = netip.AddrPortFrom(addr.Addr(), dest)
	// This version-pinned tsnet seam bypasses the generic dialer's fallback
	// to the OS network even if a peer disappears after the snapshot.
	d := n.server.Sys().Dialer.Get()
	switch network {
	case "tcp":
		return d.NetstackDialTCP(ctx, addr)
	case "udp":
		return d.NetstackDialUDP(ctx, addr)
	default:
		return nil, errUnavailable
	}
}

func (n *node) listen(network string) (net.Listener, error) {
	if network != "tcp" && network != "udp" {
		return nil, errUnavailable
	}
	return n.server.Listen(network, ":"+strconv.Itoa(port))
}

func (n *node) accept(ctx context.Context, l net.Listener, id string) (net.Conn, error) {
	stop := context.AfterFunc(ctx, func() { l.Close() })
	defer stop()
	c, err := l.Accept()
	if err != nil {
		return nil, err
	}
	who, err := n.client.WhoIs(ctx, c.RemoteAddr().String())
	if err != nil || who.Node == nil || id == "" || string(who.Node.StableID) != id {
		c.Close()
		return nil, errUnavailable
	}
	return c, nil
}
