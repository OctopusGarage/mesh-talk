//! A short, credential-free TLS handshake for the configured desktop gateway.
//! Observe the leaf even on trust failure, without accepting a failed check.
use sha2::{Digest, Sha256};
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio_rustls::{
    TlsConnector,
    rustls::{
        ClientConfig, DigitallySignedStruct, Error, SignatureScheme,
        client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        crypto::ring,
        pki_types::{CertificateDer, ServerName, UnixTime},
    },
};

#[derive(Debug)]
struct Observer {
    verifier: rustls_platform_verifier::Verifier,
    leaf: OnceLock<String>,
}

fn describe(der: &[u8]) -> Option<String> {
    if der.len() > 65536 {
        return None;
    }
    let (rest, cert) = x509_parser::parse_x509_certificate(der).ok()?;
    let start = cert.validity().not_before.timestamp();
    let end = cert.validity().not_after.timestamp();
    if !rest.is_empty() || start < 0 || end <= start {
        return None;
    }
    Some(format!(
        "{start}.{end}.{}",
        hex::encode(Sha256::digest(der))
    ))
}

impl ServerCertVerifier for Observer {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if let Some(summary) = describe(leaf.as_ref()) {
            let _ = self.leaf.set(summary);
        }
        self.verifier
            .verify_server_cert(leaf, chain, name, ocsp, now)
    }
    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.verifier.verify_tls12_signature(msg, cert, sig)
    }
    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.verifier.verify_tls13_signature(msg, cert, sig)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.verifier.supported_verify_schemes()
    }
}

async fn probe(origin: &str) -> Option<String> {
    let url = reqwest::Url::parse(origin).ok()?;
    if url.scheme() != "https" || url.origin().ascii_serialization() != origin {
        return None;
    }
    let host = url.host_str()?.trim_matches(['[', ']']);
    let name = ServerName::try_from(host.to_owned()).ok()?;
    let stream = tokio::net::TcpStream::connect((host, url.port_or_known_default()?))
        .await
        .ok()?;
    let provider = Arc::new(ring::default_provider());
    let observer = Arc::new(Observer {
        verifier: rustls_platform_verifier::Verifier::new(provider.clone()).ok()?,
        leaf: OnceLock::new(),
    });
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .ok()?
        .dangerous()
        .with_custom_certificate_verifier(observer.clone())
        .with_no_client_auth();
    let handshake = TlsConnector::from(Arc::new(config))
        .connect(name, stream)
        .await;
    let status = if handshake.is_ok() { "v" } else { "u" };
    Some(format!("1.{status}.{}", observer.leaf.get()?))
}

pub(super) async fn inspect(origin: &str) -> String {
    tokio::time::timeout(Duration::from_secs(3), probe(origin))
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| "none".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_rustls::{
        TlsAcceptor,
        rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer},
    };

    #[tokio::test]
    async fn untrusted_leaf_is_observed_but_never_accepted() {
        let key = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap();
        let leaf = key.cert.der().clone();
        let hash = hex::encode(Sha256::digest(&leaf));
        let config = ServerConfig::builder_with_provider(Arc::new(ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![leaf],
                PrivatePkcs8KeyDer::from(key.signing_key.serialize_der()).into(),
            )
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("https://{}", listener.local_addr().unwrap());
        let server = async {
            let (tcp, _) = listener.accept().await.unwrap();
            assert!(
                TlsAcceptor::from(Arc::new(config))
                    .accept(tcp)
                    .await
                    .is_err()
            );
        };
        let (_, hint) = tokio::join!(server, inspect(&origin));
        assert!(hint.starts_with("1.u."));
        assert!(hint.ends_with(&hash));
        assert!(!hint.contains("BEGIN"));
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_gateway_does_not_block_issuance() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("https://{}", listener.local_addr().unwrap());
        let start = tokio::time::Instant::now();
        assert_eq!(inspect(&origin).await, "none");
        assert_eq!(start.elapsed(), Duration::from_secs(3));
    }

    #[tokio::test]
    async fn unavailable_or_invalid_gateway_provides_no_trust_hint() {
        assert_eq!(inspect("http://localhost").await, "none");
        assert_eq!(inspect("https://user@localhost").await, "none");
        assert!(describe(&[0; 65537]).is_none());
        assert!(describe(&[1, 2, 3]).is_none());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("https://{}", listener.local_addr().unwrap());
        let (_, hint) = tokio::join!(
            async {
                drop(listener.accept().await.unwrap());
            },
            inspect(&origin)
        );
        assert_eq!(hint, "none");
    }
}
