package main

import (
	"bufio"
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"net"
	"net/url"
	"os"
	"path/filepath"
	"regexp"
	"time"

	"tailscale.com/envknob"
)

type request struct {
	Op       string `json:"op"`
	Root     string `json:"root"`
	Control  string `json:"control"`
	Hostname string `json:"hostname"`
	Network  string `json:"network"`
	Peer     string `json:"peer"`
}

type response struct {
	Path   *pathResult `json:"path,omitempty"`
	Probe  string      `json:"probe,omitempty"`
	Bridge *handoff    `json:"bridge,omitempty"`
	Error  string      `json:"error,omitempty"`
	Status *snapshot   `json:"status,omitempty"`
}

var hostname = regexp.MustCompile("^[a-zA-Z0-9]([a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?$")

func clearEnrollmentEnvironment() {
	for _, v := range []string{"TS_AUTHKEY", "TS_AUTH_KEY", "TS_CLIENT_SECRET", "TS_CLIENT_ID", "TS_ID_TOKEN", "TS_AUDIENCE", "TS_CONTROL_URL", "TSNET_FORCE_LOGIN"} {
		os.Unsetenv(v)
	}
}

func profileDir(root, control string) (string, error) {
	if !filepath.IsAbs(root) {
		return "", errors.New("absolute profile root required")
	}
	if control != "" {
		u, err := url.Parse(control)
		if err != nil || u.Hostname() == "" || u.User != nil || u.RawQuery != "" || u.Fragment != "" ||
			!(u.Scheme == "https" || u.Scheme == "http" && u.Hostname() == "127.0.0.1") {
			return "", errors.New("invalid control URL")
		}
	}
	return filepath.Join(root, fmt.Sprintf("tsnet-%x", sha256.Sum256([]byte(control)))), nil
}

// Each profile permits one pending listener per fixed service.
type session struct {
	bridges      bridgeSet
	meshListener net.Listener
	meshPeer     string
	stopWatch    func()
	n            *node
	listener     net.Listener
	expected     string
}

func (s *session) stopMesh() {
	if s.stopWatch != nil {
		s.stopWatch()
		s.stopWatch = nil
	}
	if s.meshListener != nil {
		s.meshListener.Close()
		s.meshListener = nil
	}
	s.bridges.close()
}

func (s *session) close() {
	s.stopMesh()
	if s.listener != nil {
		s.listener.Close()
		s.listener = nil
	}
	if s.n != nil {
		s.n.close()
		s.n = nil
	}
}

func (s *session) execute(ctx context.Context, r request) (response, bool) {
	fail := func(code string) (response, bool) { return response{Error: code}, false }
	if r.Op == "check" && s.n == nil {
		return response{Probe: "mesh-talk-tsnet/1"}, false
	}
	if r.Op == "stop" {
		s.close()
		return response{}, true
	}
	if r.Op == "start" {
		if s.n != nil {
			return fail("already_started")
		}
		dir, err := profileDir(r.Root, r.Control)
		if err != nil || !hostname.MatchString(r.Hostname) {
			return fail("invalid_config")
		}
		n, err := startNode(dir, r.Hostname, r.Control)
		if err != nil {
			return fail("start_failed")
		}
		s.n = n
		return response{}, false
	}
	if s.n == nil {
		return fail("not_started")
	}
	switch r.Op {
	case "mesh_path":
		return s.n.probePath(ctx, r.Peer), false
	case "mesh_watch", "mesh_dial", "mesh_listen", "mesh_accept":
		return s.mesh(ctx, r), false
	case "status", "login":
		st, err := s.n.status(ctx, r.Op == "login")
		if err != nil {
			return fail("unavailable")
		}
		return response{Status: &st}, false
	case "logout":
		// Retire streams while tsnet can still deliver TCP shutdown.
		// If logout fails, a new bridge must not inherit cancellation.
		s.stopMesh()
		s.bridges = bridgeSet{}
		if err := s.n.logout(ctx); err != nil {
			return fail("logout_failed")
		}
		s.close()
		return response{}, true
	case "listen":
		if s.listener != nil {
			return fail("busy")
		}
		st, err := s.n.client.Status(ctx)
		if err != nil {
			return fail("unavailable")
		}
		if _, err := target(st, r.Peer); err != nil {
			return fail("unknown_peer")
		}
		l, err := s.n.listen(r.Network)
		if err != nil {
			return fail("listen_failed")
		}
		s.listener = l
		s.expected = r.Peer
	case "answer":
		if s.listener == nil {
			return fail("not_listening")
		}
		l := s.listener
		s.listener = nil
		defer l.Close()
		c, err := s.n.accept(ctx, l, s.expected)
		if err != nil {
			return fail("accept_failed")
		}
		defer c.Close()
		if !verifyProbe(ctx, c, false) {
			return fail("probe_failed")
		}
	case "probe":
		c, err := s.n.dial(ctx, r.Network, r.Peer)
		if err != nil {
			return fail("dial_failed")
		}
		defer c.Close()
		if !verifyProbe(ctx, c, true) {
			return fail("probe_failed")
		}
	default:
		return fail("invalid_request")
	}
	return response{}, false
}

func verifyProbe(ctx context.Context, c net.Conn, initiator bool) bool {
	deadline, ok := ctx.Deadline()
	if !ok || c.SetDeadline(deadline) != nil {
		return false
	}
	const ping = "mesh-talk-test/1 ping"
	const pong = "mesh-talk-test/1 pong"
	write := func(frame string) bool { n, err := io.WriteString(c, frame); return err == nil && n == len(frame) }
	read := func(frame string) bool {
		buf := make([]byte, len(frame))
		_, err := io.ReadFull(c, buf)
		return err == nil && string(buf) == frame
	}
	if initiator {
		return write(ping) && read(pong)
	}
	return read(ping) && write(pong)
}

func serve(ctx context.Context, in io.Reader, out io.Writer) {
	var s session
	defer s.close()
	scanner := bufio.NewScanner(in)
	scanner.Buffer(make([]byte, 8192), 8192)
	enc := json.NewEncoder(out)
	for scanner.Scan() {
		var r request
		d := json.NewDecoder(bytes.NewReader(scanner.Bytes()))
		d.DisallowUnknownFields()
		if d.Decode(&r) != nil || d.Decode(new(any)) != io.EOF {
			if enc.Encode(response{Error: "invalid_request"}) != nil {
				return
			}
			continue
		}
		op, cancel := context.WithTimeout(ctx, 15*time.Second)
		reply, done := s.execute(op, r)
		cancel()
		if enc.Encode(reply) != nil || done {
			return
		}
	}
}

func main() {
	log.SetOutput(io.Discard)
	clearEnrollmentEnvironment()
	envknob.SetNoLogsNoSupport()
	serve(context.Background(), os.Stdin, os.Stdout)
}
