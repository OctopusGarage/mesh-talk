pub(crate) mod sources;
use std::{
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    time::Duration,
};

use reqwest::{Url, redirect::Policy};
use tokio::sync::{Semaphore, SemaphorePermit};

const CATALOG_LIMIT: usize = 128 * 1024;
const ARCHIVE_LIMIT: usize = 12 * 1024 * 1024;
static REQUESTS: Semaphore = Semaphore::const_new(2);

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "uses the live marketplace HTTPS endpoint"]
    async fn public_marketplace_downloads_catalog_and_verified_archive() {
        use sha2::{Digest, Sha256};
        use tauri::ipc::{InvokeResponseBody, IpcResponse};

        let catalog = "https://octopusgarage.github.io/marketplace/catalog.json";
        let load = |archive| async move {
            let response = download_marketplace_resource(catalog.to_owned(), archive)
                .await
                .unwrap();
            match response.body().unwrap() {
                InvokeResponseBody::Raw(bytes) => bytes,
                _ => panic!("Marketplace downloads must use raw IPC bytes"),
            }
        };
        let content = load(None).await;
        let document: serde_json::Value = serde_json::from_slice(&content).unwrap();
        assert_eq!(document["schemaVersion"], 1);
        let entry = document["packs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| {
                entry["apps"]
                    .as_array()
                    .is_some_and(|apps| apps.iter().any(|app| app == "mesh-talk"))
            })
            .min_by_key(|entry| entry["bytes"].as_u64().unwrap())
            .unwrap();
        let bytes = load(Some(entry["file"].as_str().unwrap().to_owned())).await;
        assert_eq!(bytes.len() as u64, entry["bytes"].as_u64().unwrap());
        assert_eq!(
            hex::encode(Sha256::digest(&bytes)),
            entry["sha256"].as_str().unwrap()
        );
    }

    #[test]
    fn archive_paths_stay_beside_their_catalog() {
        let catalog = Url::parse("https://example.org/Team/catalog.json").unwrap();
        let path = format!("packs/example.theme/1.0.0/{}.zip", "a".repeat(64));
        assert_eq!(
            archive_url(&catalog, &path).unwrap().path(),
            format!("/Team/{path}")
        );
        for path in [
            "../pack.zip",
            "https://other.example/pack.zip",
            "packs/../1.0.0/z.zip",
            "packs/theme/1.0.0/z.zip",
        ] {
            assert!(archive_url(&catalog, path).is_err());
        }
    }

    #[test]
    fn request_targets_bound_dns_answers_before_filtering() {
        let public = "8.8.8.8:443".parse().unwrap();
        let teredo = "[2001::1]:443".parse().unwrap();
        let mut answers = vec![public; 31];
        answers.push(teredo);
        assert_eq!(
            public_request_targets(answers.clone()).unwrap(),
            vec![public; 31]
        );
        answers.push(public);
        assert!(public_request_targets(answers).is_err());
        assert!(public_request_targets(vec![teredo]).is_err());
    }

    #[test]
    fn request_targets_preserve_special_purpose_ipv6_exclusions() {
        for address in ["2001:2::1", "2001:1ff::1"] {
            assert!(!public_address(address.parse().unwrap()), "{address}");
        }
    }

    #[test]
    fn request_targets_exclude_non_public_networks() {
        for address in [
            "127.0.0.1",
            "100.64.0.1",
            "169.254.169.254",
            "::ffff:8.8.8.8",
            "64:ff9b::7f00:1",
            "2002:7f00:1::",
            "fc00::1",
            "2001:db8::1",
        ] {
            assert!(!public_address(address.parse().unwrap()), "{address}");
        }
        assert!(public_address("8.8.8.8".parse().unwrap()));
        assert!(public_address("2606:4700::1111".parse().unwrap()));
        assert!(public_address("2001:200::1".parse().unwrap()));
    }

    #[test]
    fn request_targets_ignore_teredo_candidates_when_public_addresses_exist() {
        let addresses = vec![
            SocketAddr::new("199.59.149.207".parse().unwrap(), 443),
            SocketAddr::new("2001::c73b:946a".parse().unwrap(), 443),
        ];

        let filtered = public_request_targets(addresses).unwrap();

        assert_eq!(
            filtered,
            vec![SocketAddr::new("199.59.149.207".parse().unwrap(), 443)]
        );
    }

    #[test]
    fn request_targets_still_reject_private_addresses_mixed_with_public() {
        let addresses = vec![
            SocketAddr::new("199.59.149.207".parse().unwrap(), 443),
            SocketAddr::new("192.168.1.10".parse().unwrap(), 443),
        ];

        assert!(public_request_targets(addresses).is_err());
    }
}

fn public_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !matches!(
                (a, b, c),
                (0 | 10 | 127 | 224..=255, _, _)
                    | (100, 64..=127, _)
                    | (169, 254, _)
                    | (172, 16..=31, _)
                    | (192, 0, 0 | 2)
                    | (192, 88, 99)
                    | (192, 168, _)
                    | (198, 18 | 19, _)
                    | (198, 51, 100)
                    | (203, 0, 113)
            )
        }
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            (0x2000..=0x3fff).contains(&a)
                && !matches!((a, b), (0x2001, 0..=0x01ff | 0x0db8) | (0x2002 | 0x3fff, _))
        }
    }
}

fn public_request_targets(addresses: Vec<SocketAddr>) -> Result<Vec<SocketAddr>, &'static str> {
    // The extra answer signals truncation. Filtering first could hide it.
    if addresses.len() > 32 {
        return Err("Marketplace domain must resolve to public addresses");
    }
    let addresses = addresses
        .into_iter()
        // macOS resolvers can synthesize a Teredo candidate alongside a valid
        // public A record. It is not a routable endpoint, so discard it while
        // retaining the existing rejection for private addresses.
        .filter(|address| !is_teredo(address.ip()))
        .collect::<Vec<_>>();
    if addresses.is_empty()
        || addresses
            .iter()
            .any(|address| !public_address(address.ip()))
    {
        return Err("Marketplace domain must resolve to public addresses");
    }
    Ok(addresses)
}

fn is_teredo(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V6(ip) if ip.segments()[0] == 0x2001 && ip.segments()[1] == 0)
}

fn public_https_host(url: &Url) -> Result<&str, &'static str> {
    let host = match url.host_str() {
        Some(host) if host.parse::<IpAddr>().is_err() => host,
        _ => return Err("Marketplace links require a public HTTPS domain"),
    };
    if url.scheme() != "https"
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !host.contains('.')
        || host.ends_with('.')
    {
        return Err("Invalid marketplace link");
    }

    Ok(host)
}

async fn download(
    url: Url,
    limit: usize,
    slot: SemaphorePermit<'static>,
) -> Result<Vec<u8>, &'static str> {
    let host = public_https_host(&url)?;
    let dns_host = host.to_owned();
    // System DNS can outlive the IPC deadline. Keep the admission slot in
    // the blocking task until it really settles, then carry it into HTTP.
    let (addresses, _slot) = tokio::task::spawn_blocking(move || {
        let addresses: Vec<SocketAddr> = (dns_host.as_str(), 443)
            .to_socket_addrs()
            .map_err(|_| "Marketplace domain could not be resolved")?
            .take(33)
            .collect();
        Ok::<_, &'static str>((addresses, slot))
    })
    .await
    .map_err(|_| "Marketplace domain lookup ended unexpectedly")??;
    let addresses = public_request_targets(addresses)?;

    // Keep reqwest's automatic system proxy resolver enabled. The client is
    // configured with reqwest's `system-proxy` feature, which reads the
    // platform proxy settings on macOS and Windows and falls back to the
    // standard proxy environment variables. Calling `no_proxy()` here would
    // force a direct connection and made Marketplace unreachable on machines
    // whose network access depends on a local proxy.
    let client = reqwest::Client::builder()
        .redirect(Policy::none())
        .resolve_to_addrs(host, &addresses)
        .build()
        .map_err(|_| "Marketplace connection could not be configured")?;
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|_| "Marketplace connection failed")?;
    if !response.status().is_success() {
        return Err("Marketplace returned an unsuccessful response");
    }
    if response
        .content_length()
        .is_some_and(|size| size > limit as u64)
    {
        return Err("Marketplace response exceeds its size limit");
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Marketplace response was interrupted")?
    {
        if chunk.len() > limit - bytes.len() {
            return Err("Marketplace response exceeds its size limit");
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn archive_url(catalog: &Url, path: &str) -> Result<Url, &'static str> {
    const INVALID_PATH: &str = "Invalid marketplace archive path";
    if path.len() > 256 {
        return Err(INVALID_PATH);
    }
    let segments = path.split('/').collect::<Vec<_>>();
    let ["packs", id, version, file] = segments.as_slice() else {
        return Err(INVALID_PATH);
    };
    let valid_id = (3..=80).contains(&id.len())
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"._-".contains(&byte)
        });
    let version_parts = version.split('.').collect::<Vec<_>>();
    let valid_version = version_parts.len() == 3
        && version_parts
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()));
    let valid_hash = file.strip_suffix(".zip").is_some_and(|hash| {
        hash.len() == 64
            && hash
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    });
    if !valid_id || !valid_version || !valid_hash {
        return Err(INVALID_PATH);
    }
    catalog.join(path).map_err(|_| INVALID_PATH)
}

#[tauri::command]
pub async fn download_marketplace_resource(
    catalog_url: String,
    archive: Option<String>,
) -> Result<tauri::ipc::Response, &'static str> {
    let slot = REQUESTS.try_acquire().map_err(|_| "Marketplace is busy")?;
    if catalog_url.len() > 2048 {
        return Err("Invalid marketplace link");
    }
    let catalog = Url::parse(&catalog_url).map_err(|_| "Invalid marketplace link")?;
    public_https_host(&catalog)?;
    if !catalog.path().ends_with("/catalog.json") {
        return Err("Marketplace link must point to catalog.json");
    }
    let (url, limit) = if let Some(path) = archive {
        (archive_url(&catalog, &path)?, ARCHIVE_LIMIT)
    } else {
        (catalog, CATALOG_LIMIT)
    };
    tokio::time::timeout(Duration::from_secs(20), download(url, limit, slot))
        .await
        .map_err(|_| "Marketplace request timed out")?
        .map(tauri::ipc::Response::new)
}
