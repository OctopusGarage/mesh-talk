use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConferenceMode {
    Publish,
    Subscribe,
}

impl Node {
    pub async fn connect_conference(
        self: &Arc<Self>,
        scope: ConferenceScope,
        raw: &str,
        mode: ConferenceMode,
        lock: watch::Receiver<()>,
        receive: impl Fn(&str, u64, &[u8]) + Send + Sync + 'static,
    ) -> Result<String, NodeError> {
        let publisher = scope.publisher()?;
        let ticket = self.read_conference_ticket(&scope, raw, mode)?;
        self.trusted_media_address(&ticket)?;
        if mode == ConferenceMode::Publish && publisher != self.user_id() {
            return Err(unavailable());
        }
        let devices = vec![publisher.to_owned(), ticket.issuer.clone(), self.user_id()];
        let (reservation, life) = self.reserve_conference(
            &scope,
            devices,
            lock,
            false,
            ticket.host.user_id() == ticket.issuer
                && ticket.issuer != publisher
                && ticket.issuer != self.user_id(),
        )?;
        let mut cancelled = Box::pin(life.cancelled());
        let cap = Capability(ticket.cap);
        let open = async {
            let socket = UdpSocket::bind(if ticket.addr.is_ipv4() {
                "0.0.0.0:0"
            } else {
                "[::]:0"
            })
            .await?;
            socket.connect(ticket.addr).await?;
            voice_fanout::verify_endpoint(&socket, &cap).await?;
            if mode == ConferenceMode::Subscribe {
                voice_fanout::bind_subscriber(&socket, &cap).await?
            }
            Ok::<_, std::io::Error>(Arc::new(socket))
        };
        let socket = tokio::select! {
            biased;
            _=&mut cancelled=>return Err(unavailable()),
            result=open=>result.map_err(|_|unavailable())?,
        };
        let handle = reservation.handle.clone();
        if mode == ConferenceMode::Publish {
            let mut state = self.relay_calls.lock().expect("relay calls lock");
            let entry = state.conference.get_mut(&handle).ok_or_else(unavailable)?;
            entry.publisher = Some((socket.clone(), cap.clone()));
        }
        let event_handle = handle.clone();
        tokio::spawn(async move {
            let _reservation = reservation;
            let listen = async {
                if mode == ConferenceMode::Publish {
                    return std::future::pending().await;
                }
                let mut buf = [0; voice_fanout::MAX_MEDIA_BYTES + 128];
                let mut seen = voice_fanout::SequenceWindow::default();
                while let Ok(n) = socket.recv(&mut buf).await {
                    if let Some((sequence, bytes)) = voice_fanout::receive_packet(&cap, &buf[..n])
                        && seen.accept(sequence)
                    {
                        receive(&event_handle, sequence, bytes);
                    }
                }
            };
            tokio::select! {
                biased; _=cancelled=>(), _=tokio::time::sleep(office::LEASE)=>(), _=listen=>(),
            }
        });
        Ok(handle)
    }

    pub fn send_conference(
        &self,
        handle: &str,
        sequence: u64,
        bytes: &[u8],
    ) -> Result<(), NodeError> {
        let state = self.relay_calls.lock().expect("relay calls lock");
        let (socket, cap) = state
            .conference
            .get(handle)
            .filter(|e| {
                !e.lock.has_changed().unwrap_or(true) && !e.network.has_changed().unwrap_or(true)
            })
            .and_then(|e| e.publisher.as_ref())
            .ok_or_else(unavailable)?;
        let packet =
            voice_fanout::publish_packet(cap, sequence, bytes).map_err(|_| unavailable())?;
        socket.try_send(&packet).map_err(|_| unavailable())?;
        Ok(())
    }
}
