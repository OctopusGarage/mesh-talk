//! Four-process bridge rig. Separate UDP ports model LAN discovery scopes;
//! each participant learns E through a routed unicast query, then E introduces
//! A/B and C. DMs must cross the opaque post-office mailbox in both directions.
#[path = "support/peer_observer.rs"]
mod peer_observer;
mod support;

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Node {
    child: Child,
    input: ChildStdin,
    lines: Receiver<String>,
    name: String,
    output: Arc<Mutex<VecDeque<String>>>,
    readers: Vec<std::thread::JoinHandle<()>>,
}

// Diagnostic history is separate from the readiness receiver: retaining output
// must not consume a roster row or change which actual line admits the peer.
fn retain_output(output: &Mutex<VecDeque<String>>, stream: &str, line: &str) {
    let mut output = output.lock().unwrap();
    if output.len() == 96 {
        output.pop_front();
    }
    output.push_back(format!(
        "{stream}: {}",
        line.chars().take(1024).collect::<String>()
    ));
}

impl Node {
    fn start(dir: &std::path::Path, name: &str, port: u16, relay: bool) -> Self {
        Self::start_with_config(dir, name, port, relay, &[])
    }

    fn start_with_config(
        dir: &std::path::Path,
        name: &str,
        port: u16,
        relay: bool,
        seeds: &[(std::net::SocketAddr, &str)],
    ) -> Self {
        std::fs::create_dir_all(dir).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_mesh-talk-node"));
        command
            .args([
                "--keystore",
                dir.join("identity.keystore").to_str().unwrap(),
            ])
            .args(["--password", "pw", "--name", name])
            // Multiple disposable relays share this host; managed services use
            // the role default, while this isolated fixture requests OS ports.
            .args(["--port", "0"])
            .args(["--discovery-port", &port.to_string()]);
        if relay {
            command.args(["--post-office", "--bridge"]);
            for (remote, id) in seeds {
                command
                    .arg("--federation-peer")
                    .arg(format!("{id}@{remote}"));
            }
        } else {
            assert!(seeds.is_empty());
            command.arg("--bridge-discovery");
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let output = Arc::new(Mutex::new(VecDeque::new()));
        let (tx, lines) = mpsc::channel();
        let stdout_output = output.clone();
        let stdout_reader = std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let line = line.unwrap();
                retain_output(&stdout_output, "stdout", &line);
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let stderr_output = output.clone();
        let stderr_reader = std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines() {
                let line = match line {
                    Ok(line) => line,
                    Err(error) => {
                        retain_output(&stderr_output, "stderr read error", &error.to_string());
                        break;
                    }
                };
                retain_output(&stderr_output, "stderr", &line);
                eprintln!("{line}");
            }
        });
        Self {
            child,
            input,
            lines,
            name: name.to_owned(),
            output,
            readers: vec![stdout_reader, stderr_reader],
        }
    }

    fn recent_output(&self) -> VecDeque<String> {
        // Release the trace mutex before formatting a panic; diagnostics must
        // not poison the readers that still drain the owned child's pipes.
        self.output
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn send(&mut self, command: &str) {
        writeln!(self.input, "{command}").unwrap();
        self.input.flush().unwrap();
    }

    fn until(&self, text: &str, timeout: Duration) -> String {
        let end = Instant::now() + timeout;
        loop {
            let remaining = end.saturating_duration_since(Instant::now());
            let line = self
                .lines
                .recv_timeout(remaining)
                .unwrap_or_else(|_| panic!("node {:?} pid={} did not observe {text:?} within {timeout:?}; recent output={:?}", self.name, self.child.id(), self.recent_output()));
            if line.contains(text) {
                return line;
            }
        }
    }

    fn identity(&self, prefix: &str) -> String {
        self.until(prefix, Duration::from_secs(90))
            .split_whitespace()
            .nth(1)
            .unwrap()
            .to_owned()
    }

    fn await_peer(&mut self, id: &str) {
        let end = Instant::now() + Duration::from_secs(45);
        while Instant::now() < end {
            self.send("/peers");
            let poll_end = Instant::now() + Duration::from_millis(500);
            while Instant::now() < poll_end {
                if let Ok(line) = self.lines.recv_timeout(Duration::from_millis(100))
                    && peer_observer::is_peer_listing(&line, id)
                {
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        panic!(
            "node {:?} pid={} expected peer was not introduced within 45 seconds; recent output={:?}",
            self.name,
            self.child.id(),
            self.recent_output()
        );
    }

    fn await_relay(&mut self, id: &str, port: u16) {
        let end = Instant::now() + Duration::from_secs(30);
        while Instant::now() < end {
            self.send(&format!("/probe 127.0.0.1:{port}"));
            self.send("/peers");
            let poll_end = Instant::now() + Duration::from_secs(2);
            while Instant::now() < poll_end {
                if let Ok(line) = self.lines.recv_timeout(Duration::from_millis(150))
                    && peer_observer::is_peer_listing(&line, id)
                {
                    return;
                }
            }
        }
        panic!(
            "node {:?} pid={} expected relay via UDP port {port} was not discovered within 30 seconds; recent output={:?}",
            self.name,
            self.child.id(),
            self.recent_output()
        );
    }
}

#[test]
#[ignore = "spawns a real bridge CLI and a signed UDP responder"]
fn federation_dials_only_the_pinned_signed_endpoint() {
    use mesh_talk_core::discovery::Announce;
    use mesh_talk_core::discovery::query::{decode_query, encode_response};
    use mesh_talk_core::identity::account::Account;
    use mesh_talk_core::identity::device::DeviceIdentity;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let remote = DeviceIdentity::generate();
    let remote_id = remote.user_id();
    let account = Account::generate();
    let reserved = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let remote_tcp_port = reserved.local_addr().unwrap().port();
    let proof =
        Announce::new_post_office_with_account(&remote, &account, "remote", remote_tcp_port);
    let responder = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    responder
        .set_read_timeout(Some(Duration::from_millis(250)))
        .unwrap();
    let responder_addr = responder.local_addr().unwrap();

    let e_udp = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let e_port = e_udp.local_addr().unwrap().port();
    drop(e_udp);
    let mut e = Node::start_with_config(
        &dir.path().join("e"),
        "Relay E",
        e_port,
        true,
        &[(responder_addr, &remote_id)],
    );
    e.identity("post-office ");
    reserved.set_nonblocking(true).unwrap();
    let other = DeviceIdentity::generate();
    let wrong_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    wrong_listener.set_nonblocking(true).unwrap();
    let wrong_proof = Announce::new_post_office_with_account(
        &other,
        &Account::generate(),
        "other",
        wrong_listener.local_addr().unwrap().port(),
    );

    let stop = Arc::new(AtomicBool::new(false));
    let stopped = Arc::clone(&stop);
    let responder_task = std::thread::spawn(move || {
        let mut buf = [0u8; 2048];
        let mut first = true;
        while !stopped.load(Ordering::Relaxed) {
            if let Ok((len, source)) = responder.recv_from(&mut buf)
                && let Some(nonce) = decode_query(&buf[..len])
            {
                // The first signed response is valid for another identity.
                // Recovery must use a new probe before dialing the trusted relay.
                let reply = if first {
                    first = false;
                    encode_response(nonce, &wrong_proof, &other)
                } else {
                    encode_response(nonce, &proof, &remote)
                };
                responder.send_to(&reply.unwrap(), source).unwrap();
            }
        }
    });

    let deadline = Instant::now() + Duration::from_secs(30);
    let connected = loop {
        match reserved.accept() {
            Ok(_) => break true,
            Err(err)
                if err.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => break false,
        }
    };
    stop.store(true, Ordering::Relaxed);
    responder_task.join().unwrap();
    assert!(connected, "no connection to the signed federation endpoint");
    assert_eq!(
        wrong_listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    e.send("/peers");
}

impl Drop for Node {
    fn drop(&mut self) {
        support::stop_cli(&mut self.child, &mut self.input);
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
        if std::thread::panicking() {
            eprintln!(
                "bridge node {:?} pid={} exit={:?} recent output={:?}",
                self.name,
                self.child.id(),
                self.child.try_wait(),
                self.recent_output()
            );
        }
    }
}

#[test]
#[ignore = "four real processes and three UDP discovery scopes"]
fn bridge_introduces_both_lans_and_delivers_both_directions() {
    let dir = tempfile::tempdir().unwrap();
    let base = 49000 + (std::process::id() % 1000) as u16 * 4;
    let mut e = Node::start(&dir.path().join("e"), "E", base, true);
    let e_id = e.identity("post-office ");
    let mut a = Node::start(&dir.path().join("a"), "A", base + 1, false);
    let a_id = a.identity("node ");
    let mut b = Node::start(&dir.path().join("b"), "B", base + 2, false);
    let b_id = b.identity("node ");
    let mut c = Node::start(&dir.path().join("c"), "C", base + 3, false);
    let c_id = c.identity("node ");

    // All three can reach E. C's UDP scope is isolated from A/B's.
    for node in [&mut a, &mut b, &mut c] {
        node.await_relay(&e_id, base);
    }
    // On real LAN X, A and B hear multicast. Distinct UDP ports avoid
    // SO_REUSEPORT unicast ambiguity when simulating both on one host.
    a.await_relay(&b_id, base + 2);
    b.await_relay(&a_id, base + 1);
    c.await_peer(&a_id);
    c.await_peer(&b_id);
    a.await_peer(&c_id);
    b.await_peer(&c_id);

    c.send(&format!("/msg {} hello-from-c", &a_id[..8]));
    a.until("hello-from-c", Duration::from_secs(30));
    b.send(&format!("/msg {} hello-from-b", &c_id[..8]));
    c.until("hello-from-b", Duration::from_secs(30));
    // Keep the relay alive until after both deliveries.
    e.send("/peers");
}

#[test]
#[ignore = "four real processes and two isolated discovery scopes"]
fn reciprocal_relays_introduce_clients_without_a_selected_hub() {
    let dir = tempfile::tempdir().unwrap();
    let base = 43000 + (std::process::id() % 1000) as u16 * 4;
    let e_endpoint = std::net::SocketAddr::from(([127, 0, 0, 1], base));
    let f_endpoint = std::net::SocketAddr::from(([127, 0, 0, 1], base + 1));

    let e = Node::start(&dir.path().join("e"), "Relay E", base, true);
    let e_id = e.identity("post-office ");
    let mut f = Node::start_with_config(
        &dir.path().join("f"),
        "Relay F",
        base + 1,
        true,
        &[(e_endpoint, &e_id)],
    );
    let f_id = f.identity("post-office ");
    drop(e);
    let mut e = Node::start_with_config(
        &dir.path().join("e"),
        "Relay E",
        base,
        true,
        &[(f_endpoint, &f_id)],
    );
    assert_eq!(e.identity("post-office "), e_id);

    let mut a = Node::start(&dir.path().join("a"), "Client A", base + 2, false);
    let a_id = a.identity("node ");
    let mut b = Node::start(&dir.path().join("b"), "Client B", base + 3, false);
    let b_id = b.identity("node ");
    a.await_relay(&e_id, base);
    b.await_relay(&f_id, base + 1);
    a.await_peer(&b_id);
    b.await_peer(&a_id);
    a.send(&format!("/msg {} hello-from-a", &b_id[..8]));
    b.until("hello-from-a", Duration::from_secs(45));
    b.send(&format!("/msg {} hello-from-b", &a_id[..8]));
    a.until("hello-from-b", Duration::from_secs(45));
    e.send("/peers");
    f.send("/peers");
}

#[test]
#[ignore = "seven processes model three isolated LAN discovery scopes"]
fn three_federated_sites_keep_an_independent_local_post_office() {
    let dir = tempfile::tempdir().unwrap();
    let base = 41000 + (std::process::id() % 1000) as u16 * 8;
    let mut local = Node::start(&dir.path().join("local"), "Local C", base + 1, true);
    let local_id = local.identity("post-office ");
    let sites = [("east", base), ("west", base + 2), ("north", base + 3)];
    // Create each identity before configuring mutual trust. No relay forwards
    // another relay's TCP listener, and each client knows only its local site.
    let ids = sites.map(|(name, port)| {
        Node::start(&dir.path().join(name), name, port, true).identity("post-office ")
    });
    let _offices = sites.map(|(name, port)| {
        let pins: Vec<_> = sites
            .iter()
            .zip(&ids)
            .filter(|((_, other), _)| *other != port)
            .map(|((_, other), id)| {
                (
                    std::net::SocketAddr::from(([127, 0, 0, 1], *other)),
                    id.as_str(),
                )
            })
            .collect();
        let relay = Node::start_with_config(&dir.path().join(name), name, port, true, &pins);
        assert_eq!(
            relay.identity("post-office "),
            ids[sites.iter().position(|site| site.0 == name).unwrap()]
        );
        relay
    });
    let mut x = Node::start(&dir.path().join("x"), "X", base + 4, false);
    let x_id = x.identity("node ");
    let mut y = Node::start(&dir.path().join("y"), "Y", base + 5, false);
    let y_id = y.identity("node ");
    let mut z = Node::start(&dir.path().join("z"), "Z", base + 6, false);
    let z_id = z.identity("node ");
    x.await_relay(&local_id, base + 1);
    x.await_relay(&ids[0], base);
    y.await_relay(&ids[1], base + 2);
    z.await_relay(&ids[2], base + 3);
    for (node, peers) in [
        (&mut x, [&y_id, &z_id]),
        (&mut y, [&x_id, &z_id]),
        (&mut z, [&x_id, &y_id]),
    ] {
        for peer in peers {
            node.await_peer(peer);
        }
    }
    x.send(&format!("/msg {} x-to-y", &y_id[..8]));
    y.until("x-to-y", Duration::from_secs(45));
    y.send(&format!("/msg {} y-to-z", &z_id[..8]));
    z.until("y-to-z", Duration::from_secs(45));
    z.send(&format!("/msg {} z-to-x", &x_id[..8]));
    x.until("z-to-x", Duration::from_secs(45));
    local.send("/peers");
}
