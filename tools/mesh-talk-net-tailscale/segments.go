package main

import (
	"bytes"
	"encoding/binary"
	"math/bits"

	"tailscale.com/net/packet"
	"tailscale.com/net/tstun"
	"tailscale.com/types/ipproto"
	"tailscale.com/wgengine/filter"
)

// A 1280-byte outer link can carry 1200 inner bytes after encapsulation.
// Keep the virtual link at its IPv6 minimum. Instead, limit what our TCP
// sender learns from the peer's SYN or SYN-ACK, including on a return stream.
// The pinned tsnet dialer and listener do not expose pre-connect TCP_MAXSEG.
func limitMeshSegments(tun *tstun.Wrapper) {
	// This atomic hook runs after Tailscale policy and before netstack.
	// Install once on the private server before exposing any mesh sockets.
	hook := &tun.PostFilterPacketInboundFromWireGuardAppConnector
	next := hook.Load()
	hook.Store(func(p *packet.Parsed, w *tstun.Wrapper) filter.Response {
		if next != nil {
			if res := next(p, w); res != filter.Accept {
				return res
			}
		}
		if p.IPProto == ipproto.TCP && p.TCPFlags&packet.TCPSyn != 0 {
			port := p.Dst.Port()
			if p.TCPFlags&packet.TCPAck != 0 {
				port = p.Src.Port()
			}
			if port == meshPort && p.TCPFlags&(packet.TCPRst|packet.TCPFin) == 0 {
				clampMeshMSS(p)
			}
		}
		return filter.Accept
	})
}

// TCP subtracts its own option bytes from the advertised MSS. Reserve the
// fixed TCP and IP headers here. Only lower a well-formed existing option.
func clampMeshMSS(p *packet.Parsed) {
	const tcpBase = 20
	ipBase := 20
	if p.IPVersion == 6 {
		ipBase = 40
	}
	// Only the ordinary, data-free handshakes emitted by our two netstacks.
	// Bound the copy to 40 IP bytes plus at most 60 TCP bytes.
	raw := p.Buffer()
	tcp := p.Transport()
	if len(raw)-len(tcp) != ipBase || len(tcp) < tcpBase+4 || int(tcp[12]>>4)*4 != len(tcp) {
		return
	}
	if p.IPVersion == 4 {
		if int(binary.BigEndian.Uint16(raw[2:])) != len(raw) || binary.BigEndian.Uint16(raw[6:])&0x3fff != 0 {
			return
		}
	} else if int(binary.BigEndian.Uint16(raw[4:])) != len(tcp) {
		return
	}
	mss := uint16(tstun.WireToTUNMTU(1280)) - uint16(ipBase+tcpBase)
	pos := meshMSSOffset(tcp)
	if pos == 0 {
		return
	}
	old := binary.BigEndian.Uint16(tcp[pos:])
	if old <= mss {
		return
	}
	// Parsed views are read-only. Pass a private copy to the local stack.
	buf := bytes.Clone(raw)
	header := buf[ipBase:]
	binary.BigEndian.PutUint16(header[pos:], mss)
	// RFC 1624 incremental update preserves any pre-existing checksum error.
	// A NOP can place the option on an odd byte boundary.
	if pos%2 != 0 {
		old, mss = bits.ReverseBytes16(old), bits.ReverseBytes16(mss)
	}
	sum := uint32(^binary.BigEndian.Uint16(tcp[16:])) + uint32(^old) + uint32(mss)
	sum = (sum & 0xffff) + (sum >> 16)
	binary.BigEndian.PutUint16(header[16:], ^uint16(sum+(sum>>16)))
	meta := p.CaptureMeta
	p.Decode(buf)
	p.CaptureMeta = meta
}

// Return zero for missing, duplicate or malformed MSS options.
func meshMSSOffset(tcp []byte) int {
	pos := 0
	end := len(tcp)
	for i := 20; i < end; {
		kind := tcp[i]
		if kind == 0 { // End of options.
			break
		}
		if kind == 1 { // No operation.
			i++
			continue
		}
		if i+1 >= end || tcp[i+1] < 2 || i+int(tcp[i+1]) > end {
			return 0
		}
		if kind == 2 {
			if tcp[i+1] != 4 || pos != 0 {
				return 0
			}
			pos = i + 2
		}
		i += int(tcp[i+1])
	}
	return pos
}
