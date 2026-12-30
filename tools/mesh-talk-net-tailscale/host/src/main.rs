//! Local diagnostic client. No Tauri, WebView or host Tailscale dependency.
use mesh_talk_tailscale::{Network, Node};
use std::{
    env,
    io::{self, Write},
    path::Path,
};
use tokio::io::{AsyncBufReadExt, BufReader};

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let args: Vec<_> = env::args().collect();
    if !(4..=5).contains(&args.len()) {
        return Err(io::Error::other(
            "usage: mesh-talk-tailscale HELPER PROFILE_ROOT HOSTNAME [CONTROL_URL]",
        ));
    }
    let mut node = Node::start(
        Path::new(&args[1]),
        Path::new(&args[2]),
        &args[3],
        args.get(4).map_or("", String::as_str),
    )
    .await?;
    println!("ready");
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    loop {
        io::stdout().flush()?;
        let Some(line) = lines.next_line().await? else {
            return node.stop().await;
        };
        let fields: Vec<_> = line.split_ascii_whitespace().collect();
        let result = match fields.as_slice() {
            ["status"] => node
                .status()
                .await
                .map(|s| println!("{}", serde_json::to_string(&s).expect("status"))),
            ["login"] => node
                .login_url()
                .await
                .map(|u| println!("{}", u.as_deref().unwrap_or("pending_or_signed_in"))),
            ["stop"] => return node.stop().await,
            ["logout"] => node.logout().await.map(|()| {
                println!("ok");
            }),
            ["answer"] => node.answer().await.map(|()| println!("ok")),
            [op @ ("listen" | "probe"), proto @ ("udp" | "tcp"), id] => {
                let network = if *proto == "tcp" {
                    Network::Tcp
                } else {
                    Network::Udp
                };
                if *op == "listen" {
                    node.listen(network, id).await
                } else {
                    node.probe(network, id).await
                }
                .map(|()| println!("ok"))
            }
            _ => Err(io::Error::other("unknown command")),
        };
        if let Err(e) = result {
            println!("error {e}")
        } else if line.trim() == "logout" {
            return Ok(());
        }
    }
}
