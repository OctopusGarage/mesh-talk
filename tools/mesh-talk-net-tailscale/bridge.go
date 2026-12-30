package main

import (
	"context"
	"crypto/rand"
	"crypto/subtle"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"net"
	"strconv"
	"sync"
	"time"
)

// One private, single-use loopback handoff per TCP stream. No target port or
// local address is supplied by the caller. The child owns both legs.
const meshPort = 47480
const maxBridges = 8
const claimTimeout = 5 * time.Second

type handoff struct {
	Port  int    `json:"port"`
	Token string `json:"token"`
}

type bridgeSet struct {
	ctx    context.Context
	cancel context.CancelFunc
	slots  chan struct{}
	wg     sync.WaitGroup
}

// The control loop initializes the set before starting the optional
// inbound producer. Join that producer before closing or replacing the set.
func (b *bridgeSet) close() {
	if b.cancel != nil {
		b.cancel()
		b.wg.Wait()
	}
}

func (b *bridgeSet) attach(remote net.Conn) (*handoff, error) {
	if b.ctx == nil {
		b.ctx, b.cancel = context.WithCancel(context.Background())
		b.slots = make(chan struct{}, maxBridges)
	}
	select {
	case b.slots <- struct{}{}:
	default:
		remote.Close()
		return nil, errors.New("bridge capacity")
	}
	l, err := net.ListenTCP("tcp4", &net.TCPAddr{IP: net.IPv4(127, 0, 0, 1)})
	if err != nil {
		<-b.slots
		remote.Close()
		return nil, err
	}
	var key [32]byte
	rand.Read(key[:])
	lease := &handoff{l.Addr().(*net.TCPAddr).Port, hex.EncodeToString(key[:])}
	b.wg.Go(func() {
		defer func() { <-b.slots }()
		defer remote.Close()
		defer l.Close()
		stop := context.AfterFunc(b.ctx, func() { l.Close(); remote.Close() })
		defer stop()
		deadline := time.Now().Add(claimTimeout)
		if l.SetDeadline(deadline) != nil {
			return
		}
		local, err := l.AcceptTCP()
		if err != nil {
			return
		}
		l.Close()
		defer local.Close()
		cancelLocal := context.AfterFunc(b.ctx, func() { local.Close() })
		defer cancelLocal()
		var claim [64]byte
		if local.SetReadDeadline(deadline) != nil {
			return
		}
		if _, err = io.ReadFull(local, claim[:]); err != nil || subtle.ConstantTimeCompare(claim[:], []byte(lease.Token)) != 1 {
			return
		}
		if local.SetReadDeadline(time.Time{}) != nil {
			return
		}
		// A closed leg retires both directions. Do not leave a blocked copy
		// holding a profile open after its Mesh Talk session is cancelled.
		finished := make(chan struct{}, 2)
		copyStream := func(dst, src net.Conn) { _, _ = io.Copy(dst, src); finished <- struct{}{} }
		go copyStream(remote, local)
		go copyStream(local, remote)
		<-finished
		local.Close()
		remote.Close()
		<-finished
	})
	return lease, nil
}

func (s *session) mesh(ctx context.Context, r request) response {
	var c net.Conn
	var err error
	switch r.Op {
	case "mesh_watch":
		if s.meshListener != nil {
			return response{Error: "busy"}
		}
		l, err := s.n.server.Listen("tcp", ":"+strconv.Itoa(meshPort))
		if err != nil {
			return response{Error: "listen_failed"}
		}
		return s.startWatch(l)
	case "mesh_listen":
		if s.meshListener != nil {
			return response{Error: "busy"}
		}
		st, err := s.n.client.Status(ctx)
		if err != nil {
			return response{Error: "unavailable"}
		}
		if _, err = target(st, r.Peer); err != nil {
			return response{Error: "unknown_peer"}
		}
		l, err := s.n.server.Listen("tcp", ":"+strconv.Itoa(meshPort))
		if err != nil {
			return response{Error: "listen_failed"}
		}
		s.meshListener = l
		s.meshPeer = r.Peer
		return response{}
	case "mesh_accept":
		l := s.meshListener
		if l == nil || s.stopWatch != nil {
			return response{Error: "not_listening"}
		}
		s.meshListener = nil
		defer l.Close()
		c, err = s.n.accept(ctx, l, s.meshPeer)
	case "mesh_dial":
		c, err = s.n.dialPort(ctx, "tcp", r.Peer, meshPort)
		// Preserve expiration across the pipe without exposing a net.OpError
		// (which may contain the peer's address). A revoked target or busy
		// bridge must never qualify as an expired dial.
		if err != nil && (errors.Is(err, context.DeadlineExceeded) || errors.Is(ctx.Err(), context.DeadlineExceeded)) {
			return response{Error: "mesh_dial_timeout"}
		}
		// gonet reports TCP connect failures after the peer lookup. Keep
		// lookup, authorization and bridge failures out of this retry class.
		var op *net.OpError
		if errors.As(err, &op) && op.Op == "connect" && op.Net == "tcp" {
			return response{Error: "mesh_connect_failed"}
		}
	default:
		return response{Error: "invalid_request"}
	}
	if err != nil {
		return response{Error: "mesh_unavailable"}
	}
	lease, err := s.bridges.attach(c)
	if err != nil {
		return response{Error: "bridge_unavailable"}
	}
	return response{Bridge: lease}
}

// The host claims one long-lived, authenticated, receive-only notification
// stream. Accept never occupies the serial command pipe or polls LocalAPI.
func (s *session) startWatch(l net.Listener) response {
	reader, writer := net.Pipe()
	lease, err := s.bridges.attach(reader)
	if err != nil {
		writer.Close()
		l.Close()
		return response{Error: "bridge_unavailable"}
	}
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan struct{})
	s.meshListener = l
	s.stopWatch = func() {
		cancel()
		l.Close()
		writer.Close()
		<-done
	}
	go func() {
		defer close(done)
		defer writer.Close()
		defer l.Close()
		enc := json.NewEncoder(writer)
		for {
			c, err := l.Accept()
			if err != nil {
				return
			}
			op, stop := context.WithTimeout(ctx, claimTimeout)
			who, err := s.n.client.WhoIs(op, c.RemoteAddr().String())
			stop()
			if err != nil || who.Node == nil || who.Node.StableID == "" {
				c.Close()
				continue
			}
			stream, err := s.bridges.attach(c)
			if err != nil {
				continue
			}
			writer.SetWriteDeadline(time.Now().Add(claimTimeout))
			if enc.Encode(struct {
				Peer   string   `json:"peer"`
				Bridge *handoff `json:"bridge"`
			}{string(who.Node.StableID), stream}) != nil {
				return
			}
		}
	}()
	return response{Bridge: lease}
}
