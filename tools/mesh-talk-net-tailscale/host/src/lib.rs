//! Headless control of one dedicated tsnet child per local profile.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fmt, io, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    process::{Child, ChildStdin, ChildStdout, Command},
    time::timeout,
};

#[derive(Deserialize)]
#[serde(transparent)]
struct PrivateValue(String);

impl fmt::Debug for PrivateValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[private]")
    }
}

#[derive(Deserialize)]
struct Handoff {
    port: u16,
    token: String,
}

#[derive(Deserialize)]
struct Reply {
    path: Option<PathProbe>,
    probe: Option<String>,
    bridge: Option<Handoff>,
    error: Option<String>,
    status: Option<Status>,
}

impl Reply {
    fn checked(self) -> io::Result<Self> {
        match self.error.as_deref() {
            Some("mesh_dial_timeout") => Err(io::ErrorKind::TimedOut.into()),
            Some("mesh_connect_failed") => Err(io::ErrorKind::NotConnected.into()),
            Some(error) => Err(io::Error::other(error.to_owned())),
            None => Ok(self),
        }
    }
}

/// One user-requested sample, independent of delivery and route selection.
#[derive(Deserialize, Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PathKind {
    Direct,
    Derp,
    PeerRelay,
    Unknown,
    Unavailable,
    StatusTimedOut,
    TimedOut,
}

#[derive(Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct PathProbe {
    pub kind: PathKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub retried: bool,
}
#[derive(Deserialize, Serialize, Debug)]
pub struct Status {
    #[serde(default, skip_serializing)]
    pub scope: String,
    pub state: String,
    pub id: String,
    pub name: String,
    pub ips: Vec<std::net::IpAddr>,
    pub truncated: bool,
    pub peers: Vec<Peer>,
    #[serde(skip_serializing)]
    login_url: Option<PrivateValue>,
    #[serde(skip_serializing)]
    account: Option<PrivateValue>,
}

impl Status {
    /// For the local account panel only. Never include in diagnostics.
    pub fn account_label(&self) -> Option<&str> {
        self.account.as_ref().map(|label| label.0.as_str())
    }
}
#[derive(Deserialize, Serialize, Debug)]
pub struct Peer {
    pub id: String,
    pub name: String,
    pub online: bool,
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_explicit_mesh_deadlines_are_timeouts() {
        for (error, kind) in [
            ("mesh_dial_timeout", io::ErrorKind::TimedOut),
            ("mesh_connect_failed", io::ErrorKind::NotConnected),
            ("mesh_unavailable", io::ErrorKind::Other),
            ("bridge_unavailable", io::ErrorKind::Other),
        ] {
            let reply: Reply = serde_json::from_value(json!({"error":error})).unwrap();
            assert_eq!(reply.checked().err().unwrap().kind(), kind);
        }
    }

    #[test]
    fn path_reply_only_accepts_a_closed_classification() {
        let reply: super::Reply =
            serde_json::from_str(r#"{"path":{"kind":"derp","latency_ms":31}}"#).unwrap();
        assert_eq!(
            serde_json::to_string(&reply.path.unwrap()).unwrap(),
            r#"{"kind":"derp","latency_ms":31}"#
        );
        for raw in [
            r#"{"kind":"status_timed_out"}"#,
            r#"{"kind":"timed_out","retried":true}"#,
            r#"{"kind":"direct","latency_ms":42,"retried":true}"#,
        ] {
            let sample: super::PathProbe = serde_json::from_str(raw).unwrap();
            assert_eq!(serde_json::to_string(&sample).unwrap(), raw);
        }
        for raw in [
            r#"{"kind":"unexpected"}"#,
            r#"{"kind":"direct","endpoint":"private"}"#,
        ] {
            assert!(serde_json::from_str::<super::PathProbe>(raw).is_err());
        }
    }
    use super::*;
    #[test]
    fn auth_url_is_private() {
        let status: Status = serde_json::from_value(json!({
            "state":"NeedsLogin", "id":"", "name":"", "ips":[], "peers":[],
            "truncated": false, "login_url":"sensitive", "account":"sensitive-account"
        }))
        .unwrap();
        assert_eq!(status.account_label(), Some("sensitive-account"));
        assert!(!format!("{status:?}").contains("sensitive"));
        assert!(
            !serde_json::to_string(&status)
                .unwrap()
                .contains("sensitive")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn idle_exit_is_observable_after_a_cancelled_wait() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args([
            "-c",
            "read -r line && echo '{}' && read -r line && echo '{}' && exit 7",
        ]);
        let mut node = Node::spawn(cmd).unwrap();
        node.request(json!({"op":"start"})).await.unwrap();
        assert!(
            timeout(Duration::from_millis(30), node.wait_for_exit())
                .await
                .is_err()
        );
        node.request(json!({"op":"status"})).await.unwrap();
        timeout(Duration::from_secs(2), node.wait_for_exit())
            .await
            .unwrap();
        assert!(node.status().await.is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancelled_request_retires_the_pipe() {
        // Reply to start, then wait forever for another line after status.
        let mut cmd = Command::new("/bin/sh");
        cmd.args([
            "-c",
            "read -r line && echo '{}' && read -r line && read -r line",
        ]);
        let mut node = Node::spawn(cmd).unwrap();
        node.request(json!({"op":"start"})).await.unwrap();
        assert!(
            timeout(Duration::from_millis(50), node.status())
                .await
                .is_err()
        );
        assert_eq!(
            node.status().await.unwrap_err().kind(),
            io::ErrorKind::NotConnected
        );
    }
}

#[derive(Serialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum Network {
    Tcp,
    Udp,
}

/// A subscription to verified tsnet node IDs. Reject unbound identities
/// before starting a Mesh Talk handshake. Dropping this requires retiring
/// the corresponding node. An interrupted read cannot be resumed.
pub struct Incoming(BufReader<TcpStream>);

#[derive(Deserialize)]
struct Notification {
    peer: String,
    bridge: Handoff,
}

impl Incoming {
    pub async fn accept(&mut self) -> io::Result<(String, TcpStream)> {
        let mut bytes = Vec::new();
        (&mut self.0)
            .take(1024)
            .read_until(b'\n', &mut bytes)
            .await?;
        if bytes.last() != Some(&b'\n') {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let notice: Notification =
            serde_json::from_slice(&bytes).map_err(|_| io::ErrorKind::InvalidData)?;
        Ok((notice.peer, Node::claim(notice.bridge).await?))
    }
}

struct Process {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Process {
    async fn exchange(&mut self, request: &Value) -> io::Result<Reply> {
        let mut bytes = serde_json::to_vec(request)?;
        if bytes.len() >= 8192 {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        bytes.push(b'\n');
        self.input.write_all(&bytes).await?;
        self.input.flush().await?;
        let mut reply = Vec::new();
        (&mut self.output)
            .take(256 * 1024)
            .read_until(b'\n', &mut reply)
            .await?;
        if reply.last() != Some(&b'\n') {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        serde_json::from_slice(&reply).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))
    }
}

/// Serial control over private pipes. A cancelled exchange retires the child,
/// so a late reply cannot be consumed as the next operation's result.
pub struct Node(Option<Process>);
impl Node {
    pub async fn start(
        binary: &Path,
        root: &Path,
        hostname: &str,
        control: &str,
    ) -> io::Result<Self> {
        if !binary.is_absolute() || !root.is_absolute() {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        }
        let mut node = Self::launch(binary)?;
        node.request(json!({"op":"start","root":root,"hostname":hostname,"control":control}))
            .await?;
        Ok(node)
    }

    /// Exercise the installed pipe protocol without enrollment, a state directory
    /// or an outbound network request. Use exactly the same launcher as start.
    pub async fn check_installation(binary: &Path) -> io::Result<()> {
        let mut node = Self::launch(binary)?;
        let reply = node.command(json!({"op":"check"})).await?;
        if reply.probe.as_deref() != Some("mesh-talk-tsnet/1") {
            return Err(io::ErrorKind::InvalidData.into());
        }
        node.stop().await
    }

    fn launch(binary: &Path) -> io::Result<Self> {
        if !binary.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut cmd = Command::new(binary);
        for (key, _) in std::env::vars_os() {
            let name = key.to_string_lossy().to_ascii_uppercase();
            if name.starts_with("TS_") || name.starts_with("TSNET_") {
                cmd.env_remove(key);
            }
        }
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        Self::spawn(cmd)
    }

    fn spawn(mut cmd: Command) -> io::Result<Self> {
        let mut child = cmd
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let input = child.stdin.take().expect("piped stdin");
        let output = BufReader::new(child.stdout.take().expect("piped stdout"));
        Ok(Self(Some(Process {
            child,
            input,
            output,
        })))
    }

    async fn command(&mut self, request: Value) -> io::Result<Reply> {
        let mut process = self.0.take().ok_or(io::ErrorKind::NotConnected)?;
        let reply = timeout(Duration::from_secs(20), process.exchange(&request)).await??;
        self.0 = Some(process);
        reply.checked()
    }

    async fn request(&mut self, request: Value) -> io::Result<Option<Status>> {
        Ok(self.command(request).await?.status)
    }

    /// Arm one incoming Mesh Talk stream from the chosen tailnet node.
    pub async fn listen_mesh(&mut self, peer: &str) -> io::Result<()> {
        self.request(json!({"op":"mesh_listen","peer":peer}))
            .await
            .map(drop)
    }

    /// Receive the armed stream. Its local socket address is never peer identity.
    pub async fn accept_mesh(&mut self) -> io::Result<TcpStream> {
        self.open_mesh(json!({"op":"mesh_accept"})).await
    }

    /// Dial only the selected node's embedded Mesh Talk port. The caller must
    /// still pin the remote Mesh Talk identity during Noise authentication.
    pub async fn dial_mesh(&mut self, peer: &str) -> io::Result<TcpStream> {
        self.open_mesh(json!({"op":"mesh_dial","peer":peer})).await
    }

    pub async fn probe_path(&mut self, peer: &str) -> io::Result<PathProbe> {
        self.command(json!({"op":"mesh_path","peer":peer}))
            .await?
            .path
            .ok_or(io::ErrorKind::InvalidData.into())
    }

    /// One passive listener per instance. Dial, status and shutdown stay
    /// available over the independent, serialized control pipe.
    pub async fn watch_mesh(&mut self) -> io::Result<Incoming> {
        let stream = self.open_mesh(json!({"op":"mesh_watch"})).await?;
        Ok(Incoming(BufReader::new(stream)))
    }

    async fn open_mesh(&mut self, command: Value) -> io::Result<TcpStream> {
        let handoff = self
            .command(command)
            .await?
            .bridge
            .ok_or(io::ErrorKind::InvalidData)?;
        Self::claim(handoff).await
    }

    async fn claim(handoff: Handoff) -> io::Result<TcpStream> {
        if handoff.port == 0
            || handoff.token.len() != 64
            || !handoff.token.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        timeout(Duration::from_secs(5), async {
            let mut stream =
                TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, handoff.port)).await?;
            stream.set_nodelay(true)?;
            stream.write_all(handoff.token.as_bytes()).await?;
            Ok(stream)
        })
        .await?
    }

    /// Cancellation-safe while an interactive login or machine approval is pending.
    /// No status request is needed to observe a dead process.
    pub async fn wait_for_exit(&mut self) {
        if let Some(process) = self.0.as_mut() {
            let _ = process.child.wait().await;
            self.0.take();
        }
    }

    pub async fn status(&mut self) -> io::Result<Status> {
        self.request(json!({"op":"status"}))
            .await?
            .ok_or(io::ErrorKind::InvalidData.into())
    }
    /// Return the interactive URL only to a local user who requested sign-in.
    /// None means no challenge is currently available.
    pub async fn login_url(&mut self) -> io::Result<Option<String>> {
        Ok(self
            .request(json!({"op":"login"}))
            .await?
            .ok_or(io::ErrorKind::InvalidData)?
            .login_url
            .map(|url| url.0))
    }
    pub async fn listen(&mut self, network: Network, peer: &str) -> io::Result<()> {
        self.request(json!({"op":"listen","network":network,"peer":peer}))
            .await
            .map(drop)
    }
    pub async fn answer(&mut self) -> io::Result<()> {
        self.request(json!({"op":"answer"})).await.map(drop)
    }
    pub async fn probe(&mut self, network: Network, peer: &str) -> io::Result<()> {
        self.request(json!({"op":"probe","network":network,"peer":peer}))
            .await
            .map(drop)
    }
    async fn finish(&mut self, op: &str) -> io::Result<()> {
        self.request(json!({"op":op})).await?;
        let mut p = self.0.take().ok_or(io::ErrorKind::NotConnected)?;
        drop(p.input);
        if !timeout(Duration::from_secs(5), p.child.wait())
            .await??
            .success()
        {
            return Err(io::Error::other("helper failed"));
        }
        Ok(())
    }
    pub async fn logout(&mut self) -> io::Result<()> {
        self.finish("logout").await
    }
    pub async fn stop(mut self) -> io::Result<()> {
        self.finish("stop").await
    }
}
