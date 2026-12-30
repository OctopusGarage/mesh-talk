package main

import (
	"bytes"
	"context"
	"encoding/binary"
	"io"
	"net"
	"net/netip"
	"strconv"
	"sync/atomic"
	"testing"
	"time"

	"tailscale.com/net/packet"
	"tailscale.com/net/tstun"
	"tailscale.com/types/ipproto"
	"tailscale.com/wgengine/filter"
)

func TestMeshSegmentLimit(t *testing.T) {
	// A synthetic header suffices here. The pseudo-header is invariant, so
	// the ones' complement sum including the checksum must stay the same.
	sum := func(tcp []byte) uint32 {
		var total uint32
		for len(tcp) >= 2 {
			total += uint32(binary.BigEndian.Uint16(tcp))
			total = total&0xffff + total>>16
			tcp = tcp[2:]
		}
		return total
	}
	mss := []byte{2, 4, 5, 180} // 1460
	for _, tc := range []struct {
		name     string
		ip       int
		src, dst uint16
		flags    packet.TCPFlag
		options  []byte
		want     uint16
	}{
		{"listener", 20, 1234, meshPort, packet.TCPSyn, mss, 1160},
		{"dialer", 40, meshPort, 1234, packet.TCPSynAck, mss, 1140},
		{"odd offset", 20, 1234, meshPort, packet.TCPSyn, []byte{1, 2, 4, 5, 180, 0, 0, 0}, 1160},
		{"lower", 20, 1234, meshPort, packet.TCPSyn, []byte{2, 4, 4, 0}, 0},
		{"no MSS", 40, 1234, meshPort, packet.TCPSyn, []byte{3, 3, 7, 0}, 0},
		{"end", 20, 1234, meshPort, packet.TCPSyn, []byte{0, 2, 4, 5, 180, 0, 0, 0}, 0},
		{"duplicate", 20, 1234, meshPort, packet.TCPSyn, bytes.Repeat(mss, 2), 0},
		{"malformed", 20, 1234, meshPort, packet.TCPSyn, []byte{2, 4, 5, 180, 3, 0, 0, 0}, 0},
		{"truncated", 20, 1234, meshPort, packet.TCPSyn, []byte{1, 2, 4, 5}, 0},
		{"other service", 20, meshPort, 1234, packet.TCPSyn, mss, 0},
		{"established", 20, 1234, meshPort, packet.TCPAck, mss, 0},
		{"reset", 20, 1234, meshPort, packet.TCPSyn | packet.TCPRst, mss, 0},
	} {
		t.Run(tc.name, func(t *testing.T) {
			raw := make([]byte, tc.ip+20+len(tc.options))
			tcp := raw[tc.ip:]
			if tc.ip == 20 {
				raw[0], raw[9] = 0x45, byte(ipproto.TCP)
				binary.BigEndian.PutUint16(raw[2:], uint16(len(raw)))
			} else {
				raw[0], raw[6] = 0x60, byte(ipproto.TCP)
				binary.BigEndian.PutUint16(raw[4:], uint16(len(tcp)))
			}
			binary.BigEndian.PutUint16(tcp, tc.src)
			binary.BigEndian.PutUint16(tcp[2:], tc.dst)
			tcp[12], tcp[13] = byte(len(tcp)/4)<<4, byte(tc.flags)
			copy(tcp[20:], tc.options)
			original := bytes.Clone(raw)
			var p packet.Parsed
			p.Decode(raw)
			var w tstun.Wrapper
			verdict := filter.DropSilently
			w.PostFilterPacketInboundFromWireGuardAppConnector.Store(func(*packet.Parsed, *tstun.Wrapper) filter.Response {
				return verdict
			})
			limitMeshSegments(&w)
			run := w.PostFilterPacketInboundFromWireGuardAppConnector.Load()
			if run(&p, &w) != verdict || !bytes.Equal(p.Buffer(), original) {
				t.Fatal("prior filter decision lost")
			}
			verdict = filter.Accept
			if run(&p, &w) != filter.Accept || !bytes.Equal(raw, original) {
				t.Fatal("changed verdict or borrowed packet")
			}
			if tc.want == 0 {
				if !bytes.Equal(p.Buffer(), raw) {
					t.Fatal("unexpected header change")
				}
				return
			}
			got := p.Transport()
			if binary.BigEndian.Uint16(got[meshMSSOffset(got):]) != tc.want || sum(got) != sum(tcp) {
				t.Fatal("unexpected MSS or checksum change")
			}
		})
	}
}

// Simulate a path that silently loses fragmented datagrams. Inspect only
// locally generated test traffic after decapsulation, before TCP can merge
// segments. The limit includes WireGuard, UDP and the outer IPv6 header.
func limitedMeshPath(t *testing.T, n *node) {
	t.Helper()
	hook := &n.server.Sys().Tun.Get().PostFilterPacketInboundFromWireGuardAppConnector
	next := hook.Load()
	var full, dropped atomic.Int32
	hook.Store(func(p *packet.Parsed, w *tstun.Wrapper) filter.Response {
		if p.IPProto == ipproto.TCP && (p.Src.Port() == meshPort || p.Dst.Port() == meshPort) {
			padded := (len(p.Buffer()) + 15) &^ 15
			if tstun.TUNToWireMTU(tstun.TUNMTU(padded)) > 1280 {
				dropped.Add(1)
				return filter.DropSilently
			}
			if padded >= 1024 {
				full.Add(1)
			}
		}
		if next != nil {
			return next(p, w)
		}
		return filter.Accept
	})
	t.Cleanup(func() {
		hook.Store(next)
		if full.Load() == 0 || dropped.Load() != 0 {
			t.Errorf("mesh path: %d large segments passed, %d oversized segments dropped", full.Load(), dropped.Load())
		}
	})
}

func testMeshPacketBudget(t *testing.T, parent context.Context, a, b *node, sender string) {
	ip4, ip6 := b.server.TailscaleIPs()
	for family, ip := range map[string]netip.Addr{"IPv4": ip4, "IPv6": ip6} {
		t.Run(family, func(t *testing.T) {
			if !ip.IsValid() {
				t.Fatal("missing test address")
			}
			limitedMeshPath(t, a)
			limitedMeshPath(t, b)
			ctx, cancel := context.WithTimeout(parent, 5*time.Second)
			defer cancel()
			l, err := b.server.Listen("tcp", ":"+strconv.Itoa(meshPort))
			if err != nil {
				t.Fatal(err)
			}
			defer l.Close()
			out, err := a.server.Sys().Dialer.Get().NetstackDialTCP(ctx, netip.AddrPortFrom(ip, meshPort))
			if err != nil {
				t.Fatal("mesh TCP dial failed")
			}
			defer out.Close()
			in, err := b.accept(ctx, l, sender)
			if err != nil {
				t.Fatal("authenticated mesh accept failed")
			}
			defer in.Close()
			deadline, _ := ctx.Deadline()
			send := func(from, to net.Conn, data []byte) {
				t.Helper()
				if from.SetWriteDeadline(deadline) != nil || to.SetReadDeadline(deadline) != nil {
					t.Fatal("cannot bound mesh transfer")
				}
				if _, err := from.Write(data); err != nil {
					t.Fatal("mesh write failed")
				}
				buf := make([]byte, len(data))
				if n, err := io.ReadFull(to, buf); err != nil || !bytes.Equal(buf, data) {
					t.Fatalf("received %d of %d bytes", n, len(data))
				}
			}
			send(out, in, []byte("ping"))
			send(in, out, []byte("pong"))
			send(in, out, bytes.Repeat([]byte("return"), 4096))
			send(out, in, bytes.Repeat([]byte("forward"), 4096))
		})
	}
}
