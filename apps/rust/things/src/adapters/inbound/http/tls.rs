//! Per-device TLS termination for the portal.
//!
//! The portal serves HTTPS with a self-signed certificate so browsers treat
//! the LAN origin as a secure context: `navigator.mediaDevices.getUserMedia`
//! (and therefore the camera talk feature) only exists on secure contexts.
//! The certificate is provisioned on first boot and persisted under
//! `/userdata` so it survives restarts and OTA upgrades; the private key is
//! root-only and never leaves the device.
//!
//! A managed certificate (for example a Let's Encrypt identity installed by
//! `acme.sh`) can coexist with the self-signed identity. The managed chain is
//! selected by SNI for the configured public hostname, while IP-literal and
//! LAN accesses keep using the self-signed identity. Managed files are never
//! generated or rotated by the portal.

use std::{
    fs,
    io::{self, ErrorKind},
    net::{Ipv6Addr, SocketAddr},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
    sync::Arc,
    time::Duration,
};

use tokio::task::JoinSet;
use tokio_rustls::{
    rustls::{
        pki_types::{
            pem::PemObject,
            {CertificateDer, PrivateKeyDer},
        },
        server::{ClientHello, ResolvesServerCert},
        sign::CertifiedKey,
        ServerConfig,
    },
    TlsAcceptor,
};

use super::LAN_ADDRESS;
use crate::logging::{self, Level};

const CERT_DIRECTORY: &str = "/userdata/hyz-things/tls";
const CERTIFICATE_FILE: &str = "server.crt";
const PRIVATE_KEY_FILE: &str = "server.key";
const IPV6_SAN_FILE: &str = "server.ipv6-san";
const MANAGED_CERTIFICATE_FILE: &str = "managed.crt";
const MANAGED_PRIVATE_KEY_FILE: &str = "managed.key";
const CERTIFICATE_VALIDITY_YEARS: u16 = 10;

/// Loads or provisions the persisted TLS identities.
///
/// The self-signed identity covers LAN and IP-literal access. The optional
/// managed identity is selected by SNI for the configured public hostname.
pub struct PortalTls {
    acceptor: TlsAcceptor,
}

impl PortalTls {
    /// Reuses the persisted identities, refreshing only the self-signed IPv6 SAN.
    pub fn load_or_generate(
        public_ipv6: Option<Ipv6Addr>,
        public_hostname: Option<&str>,
    ) -> Result<Self, String> {
        let acceptor =
            load_or_generate_in(Path::new(CERT_DIRECTORY), public_ipv6, public_hostname)?;
        Ok(Self { acceptor })
    }

    pub fn acceptor(&self) -> TlsAcceptor {
        self.acceptor.clone()
    }
}

fn load_or_generate_in(
    directory: &Path,
    public_ipv6: Option<Ipv6Addr>,
    public_hostname: Option<&str>,
) -> Result<TlsAcceptor, String> {
    let self_signed = match load_persisted_certificate(directory, public_ipv6) {
        Some(identity) => identity,
        None => {
            let certificate_path = directory.join(CERTIFICATE_FILE);
            let private_key_path = directory.join(PRIVATE_KEY_FILE);
            let identity = generate_certificate(&certificate_path, &private_key_path, public_ipv6)?;
            let ipv6_san_path = directory.join(IPV6_SAN_FILE);
            match public_ipv6 {
                Some(public_ipv6) => {
                    write_private(&ipv6_san_path, format!("{public_ipv6}\n").as_bytes())?
                }
                None => remove_if_present(&ipv6_san_path)?,
            }
            identity
        }
    };

    let managed = match public_hostname {
        Some(_) => match load_managed_identity(directory) {
            Ok(Some(identity)) => Some(identity),
            Ok(None) => {
                logging::event(
                    Level::Info,
                    "tls",
                    "load_identity",
                    "managed_identity_absent",
                    None,
                    None,
                    None,
                    None,
                );
                None
            }
            Err(error_code) => {
                logging::event(
                    Level::Warn,
                    "tls",
                    "load_identity",
                    "managed_identity_unavailable",
                    Some(error_code),
                    None,
                    None,
                    None,
                );
                None
            }
        },
        None => None,
    };

    build_acceptor(self_signed, managed, public_hostname)
}

fn load_persisted_certificate(
    directory: &Path,
    public_ipv6: Option<Ipv6Addr>,
) -> Option<CertifiedKey> {
    let certificate_path = directory.join(CERTIFICATE_FILE);
    let private_key_path = directory.join(PRIVATE_KEY_FILE);
    if !certificate_path.exists() || !private_key_path.exists() {
        return None;
    }

    let persisted_ipv6_san = fs::read_to_string(directory.join(IPV6_SAN_FILE))
        .ok()
        .and_then(|value| value.trim().parse::<Ipv6Addr>().ok());
    if public_ipv6.is_some_and(|address| persisted_ipv6_san != Some(address)) {
        return None;
    }

    match load_identity(&certificate_path, &private_key_path) {
        Ok(identity) => Some(identity),
        Err(_error) => {
            logging::event(
                Level::Warn,
                "tls",
                "load_identity",
                "dependency_unavailable",
                Some("tls_identity_unreadable"),
                None,
                None,
                None,
            );
            None
        }
    }
}

fn load_managed_identity(directory: &Path) -> Result<Option<CertifiedKey>, &'static str> {
    let certificate_path = directory.join(MANAGED_CERTIFICATE_FILE);
    let private_key_path = directory.join(MANAGED_PRIVATE_KEY_FILE);
    match (certificate_path.exists(), private_key_path.exists()) {
        (false, false) => return Ok(None),
        (true, true) => {}
        _ => return Err("managed_tls_identity_incomplete"),
    }

    validate_managed_file(&certificate_path, false)
        .map_err(|_| "managed_tls_identity_unreadable")?;
    validate_managed_file(&private_key_path, true)
        .map_err(|_| "managed_tls_identity_unreadable")?;
    load_identity(&certificate_path, &private_key_path)
        .map(Some)
        .map_err(|_| "managed_tls_identity_unreadable")
}

fn validate_managed_file(path: &Path, private: bool) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_file() || (private && metadata.mode() & 0o077 != 0) {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "managed TLS files must be root-only regular files",
        ));
    }
    Ok(())
}

fn remove_if_present(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("cannot remove {}: {error}", path.display())),
    }
}

fn load_identity(certificate_path: &Path, private_key_path: &Path) -> io::Result<CertifiedKey> {
    let certificates = read_certificate_chain(certificate_path)?;
    let private_key = read_private_key(private_key_path)?;
    certified_key(certificates, private_key)
}

fn read_certificate_chain(path: &Path) -> io::Result<Vec<CertificateDer<'static>>> {
    let pem = fs::read(path)?;
    let certificates = CertificateDer::pem_slice_iter(&pem)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            io::Error::new(
                ErrorKind::InvalidData,
                format!("TLS certificate chain is not valid PEM: {error}"),
            )
        })?;
    if certificates.is_empty() {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "TLS certificate chain is empty",
        ));
    }
    Ok(certificates)
}

fn read_private_key(path: &Path) -> io::Result<PrivateKeyDer<'static>> {
    let pem = fs::read(path)?;
    PrivateKeyDer::from_pem_slice(&pem).map_err(|error| {
        io::Error::new(
            ErrorKind::InvalidData,
            format!("TLS private key is not valid PEM: {error}"),
        )
    })
}

fn certified_key(
    certificates: Vec<CertificateDer<'static>>,
    private_key: PrivateKeyDer<'static>,
) -> io::Result<CertifiedKey> {
    let provider = tokio_rustls::rustls::crypto::ring::default_provider();
    CertifiedKey::from_der(certificates, private_key, &provider).map_err(|error| {
        io::Error::new(
            ErrorKind::InvalidData,
            format!("TLS identity is invalid: {error}"),
        )
    })
}

fn generate_certificate(
    certificate_path: &Path,
    private_key_path: &Path,
    public_ipv6: Option<Ipv6Addr>,
) -> Result<CertifiedKey, String> {
    use rcgen::{date_time_ymd, CertificateParams, DnType, KeyPair};

    let key_pair =
        KeyPair::generate().map_err(|error| format!("TLS key generation failed: {error}"))?;
    // rcgen parses each string: IP literals become IP SANs, everything else a
    // DNS name. The LAN address must be present so browsers accept the
    // self-signed certificate for the exact origin users type.
    let mut subject_alt_names = vec![LAN_ADDRESS.to_string(), "hyz-things.local".to_owned()];
    if let Some(public_ipv6) = public_ipv6 {
        subject_alt_names.push(public_ipv6.to_string());
    }
    let mut params = CertificateParams::new(subject_alt_names)
        .map_err(|error| format!("TLS certificate parameters are invalid: {error}"))?;
    params
        .distinguished_name
        .push(DnType::CommonName, "hyz-things");
    params.not_before = date_time_ymd(2025, 1, 1);
    params.not_after = date_time_ymd(2025 + i32::from(CERTIFICATE_VALIDITY_YEARS), 1, 1);
    let certificate = params
        .self_signed(&key_pair)
        .map_err(|error| format!("TLS self-signing failed: {error}"))?;

    let directory = certificate_path
        .parent()
        .expect("certificate path must have a parent");
    fs::create_dir_all(directory)
        .map_err(|error| format!("cannot create {}: {error}", directory.display()))?;
    write_private(certificate_path, certificate.pem().as_bytes())?;
    write_private(private_key_path, key_pair.serialize_pem().as_bytes())?;

    let certificates = vec![certificate.der().clone()];
    let private_key = PrivateKeyDer::try_from(key_pair.serialize_der())
        .map_err(|error| format!("generated private key is unusable: {error}"))?;
    certified_key(certificates, private_key)
        .map_err(|error| format!("generated TLS identity is unusable: {error}"))
}

fn write_private(path: &Path, contents: &[u8]) -> Result<(), String> {
    use std::io::Write;

    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true).mode(0o600);
    let mut file = options
        .open(path)
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    file.write_all(contents)
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    file.sync_all()
        .map_err(|error| format!("cannot flush {}: {error}", path.display()))
}

fn build_acceptor(
    self_signed: CertifiedKey,
    managed: Option<CertifiedKey>,
    public_hostname: Option<&str>,
) -> Result<TlsAcceptor, String> {
    let resolver = PortalCertificateResolver {
        self_signed: Arc::new(self_signed),
        managed: managed.map(Arc::new),
        public_hostname: public_hostname.map(str::to_owned),
    };
    let mut config = ServerConfig::builder()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(resolver));
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(config)))
}

#[derive(Debug)]
struct PortalCertificateResolver {
    self_signed: Arc<CertifiedKey>,
    managed: Option<Arc<CertifiedKey>>,
    public_hostname: Option<String>,
}

impl ResolvesServerCert for PortalCertificateResolver {
    fn resolve(&self, client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        if let (Some(managed), Some(expected), Some(requested)) = (
            self.managed.as_ref(),
            self.public_hostname.as_deref(),
            client_hello.server_name(),
        ) {
            if requested
                .trim_end_matches('.')
                .eq_ignore_ascii_case(expected)
            {
                return Some(managed.clone());
            }
        }
        Some(self.self_signed.clone())
    }
}

const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_PENDING_TLS_HANDSHAKES: usize = 32;

enum HandshakeOutcome {
    Accepted(
        Box<tokio_rustls::server::TlsStream<tokio::net::TcpStream>>,
        SocketAddr,
    ),
    Rejected {
        peer: SocketAddr,
        timed_out: bool,
    },
}

async fn complete_handshake(
    acceptor: TlsAcceptor,
    stream: tokio::net::TcpStream,
    peer: SocketAddr,
) -> HandshakeOutcome {
    match tokio::time::timeout(TLS_HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await {
        Ok(Ok(tls_stream)) => HandshakeOutcome::Accepted(Box::new(tls_stream), peer),
        Ok(Err(_error)) => HandshakeOutcome::Rejected {
            peer,
            timed_out: false,
        },
        Err(_elapsed) => HandshakeOutcome::Rejected {
            peer,
            timed_out: true,
        },
    }
}

/// Terminates TLS on top of any plain TCP `axum::serve::Listener`, so the LAN
/// and Tailscale management listeners share one TLS identity. Handshakes run
/// concurrently with a fixed limit and timeout so an incomplete client cannot
/// block later connections.
pub struct TlsListener<L> {
    inner: L,
    acceptor: TlsAcceptor,
    handshakes: JoinSet<HandshakeOutcome>,
    pending_handshakes: usize,
}

impl<L> TlsListener<L>
where
    L: axum::serve::Listener<Io = tokio::net::TcpStream, Addr = SocketAddr>,
{
    pub fn new(inner: L, acceptor: TlsAcceptor) -> Self {
        Self {
            inner,
            acceptor,
            handshakes: JoinSet::new(),
            pending_handshakes: 0,
        }
    }
}

impl<L> axum::serve::Listener for TlsListener<L>
where
    L: axum::serve::Listener<Io = tokio::net::TcpStream, Addr = SocketAddr>,
{
    type Io = tokio_rustls::server::TlsStream<tokio::net::TcpStream>;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            if self.pending_handshakes >= MAX_PENDING_TLS_HANDSHAKES {
                match self.handshakes.join_next().await {
                    Some(result) => {
                        self.pending_handshakes -= 1;
                        if let Some(accepted) = self.handle_handshake_result(result) {
                            return accepted;
                        }
                    }
                    None => self.pending_handshakes = 0,
                }
                continue;
            }

            tokio::select! {
                biased;
                result = self.handshakes.join_next(), if self.pending_handshakes > 0 => {
                    match result {
                        Some(result) => {
                            self.pending_handshakes -= 1;
                            if let Some(accepted) = self.handle_handshake_result(result) {
                                return accepted;
                            }
                        }
                        None => self.pending_handshakes = 0,
                    }
                }
                (stream, peer) = self.inner.accept() => {
                    let acceptor = self.acceptor.clone();
                    self.handshakes.spawn(async move {
                        complete_handshake(acceptor, stream, peer).await
                    });
                    self.pending_handshakes += 1;
                }
            }
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}

impl<L> TlsListener<L>
where
    L: axum::serve::Listener<Io = tokio::net::TcpStream, Addr = SocketAddr>,
{
    fn handle_handshake_result(
        &self,
        result: Result<HandshakeOutcome, tokio::task::JoinError>,
    ) -> Option<(
        tokio_rustls::server::TlsStream<tokio::net::TcpStream>,
        SocketAddr,
    )> {
        match result {
            Ok(HandshakeOutcome::Accepted(stream, peer)) => Some((*stream, peer)),
            Ok(HandshakeOutcome::Rejected { peer, timed_out }) => {
                let listener = self.inner.local_addr().unwrap_or(peer);
                logging::tls_handshake_result(listener, peer, timed_out);
                None
            }
            Err(_error) => {
                logging::event(
                    Level::Error,
                    "tls",
                    "handshake",
                    "worker_failed",
                    Some("tls_handshake_worker_failed"),
                    None,
                    None,
                    None,
                );
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::serve::Listener;
    use std::{
        net::{IpAddr, Ipv4Addr},
        os::unix::fs::PermissionsExt,
        path::PathBuf,
        time::Duration,
    };
    use tokio_rustls::rustls::pki_types::ServerName;

    fn test_directory(label: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("hyz-things-tls-{label}-{}", std::process::id()));
        fs::remove_dir_all(&directory).ok();
        fs::create_dir_all(&directory).expect("create test TLS directory");
        directory
    }

    fn read_first_certificate(path: &Path) -> CertificateDer<'static> {
        let pem = fs::read(path).expect("read certificate PEM");
        CertificateDer::from_pem_slice(&pem).expect("parse first certificate")
    }

    /// Writes a managed identity and returns its leaf certificate.
    fn write_managed_identity(directory: &Path, dns_name: &str) -> CertificateDer<'static> {
        let key_pair = rcgen::KeyPair::generate().expect("generate managed key");
        let params = rcgen::CertificateParams::new(vec![dns_name.to_owned()])
            .expect("create managed certificate parameters");
        let certificate = params
            .self_signed(&key_pair)
            .expect("create managed certificate");
        fs::write(directory.join(MANAGED_CERTIFICATE_FILE), certificate.pem())
            .expect("write managed certificate");
        let private_key_path = directory.join(MANAGED_PRIVATE_KEY_FILE);
        fs::write(&private_key_path, key_pair.serialize_pem()).expect("write managed key");
        fs::set_permissions(&private_key_path, fs::Permissions::from_mode(0o600))
            .expect("restrict managed key");
        certificate.der().clone()
    }

    fn extra_certificate(dns_name: &str) -> (String, CertificateDer<'static>) {
        let key_pair = rcgen::KeyPair::generate().expect("generate extra key");
        let params = rcgen::CertificateParams::new(vec![dns_name.to_owned()])
            .expect("create extra certificate parameters");
        let certificate = params
            .self_signed(&key_pair)
            .expect("create extra certificate");
        (certificate.pem(), certificate.der().clone())
    }

    async fn handshake_peer_chain(
        acceptor: TlsAcceptor,
        server_name: ServerName<'static>,
    ) -> Vec<CertificateDer<'static>> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind handshake test listener");
        let address = listener.local_addr().expect("read handshake test address");
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept test client");
            acceptor.accept(stream).await
        });

        let client_config = tokio_rustls::rustls::ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(SkipServerVerification::new())
            .with_no_client_auth();
        let connector = tokio_rustls::TlsConnector::from(Arc::new(client_config));
        let stream = tokio::net::TcpStream::connect(address)
            .await
            .expect("connect handshake test client");
        let tls = connector
            .connect(server_name, stream)
            .await
            .expect("complete handshake test client");
        let chain = tls
            .get_ref()
            .1
            .peer_certificates()
            .map(<[CertificateDer<'_>]>::to_vec)
            .unwrap_or_default();
        server
            .await
            .expect("join handshake test server")
            .expect("complete handshake test server");
        drop(tls);
        chain
    }

    #[test]
    fn generated_self_signed_identity_round_trips() {
        let directory = test_directory("round-trip");
        let certificate_path = directory.join(CERTIFICATE_FILE);
        let private_key_path = directory.join(PRIVATE_KEY_FILE);

        let generated = generate_certificate(&certificate_path, &private_key_path, None)
            .expect("certificate generation must succeed");
        assert!(certificate_path.exists());
        assert!(private_key_path.exists());
        let key_mode = std::fs::metadata(&private_key_path)
            .expect("private key metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(key_mode, 0o600, "private key must be root-only");

        let loaded = load_identity(&certificate_path, &private_key_path)
            .expect("persisted identity must load back");
        drop(generated);
        drop(loaded);

        std::fs::remove_dir_all(&directory).ok();
    }

    #[test]
    fn generated_certificate_covers_the_lan_address() {
        let directory =
            std::env::temp_dir().join(format!("hyz-things-tls-san-test-{}", std::process::id()));
        let certificate_path = directory.join(CERTIFICATE_FILE);
        let private_key_path = directory.join(PRIVATE_KEY_FILE);
        generate_certificate(&certificate_path, &private_key_path, None)
            .expect("certificate generation must succeed");

        let pem = std::fs::read_to_string(&certificate_path).expect("certificate PEM");
        let certificate = CertificateDer::from_pem_slice(pem.as_bytes())
            .expect("generated certificate must parse");
        let der = certificate.as_ref();
        let lan_octets = LAN_ADDRESS.octets();
        assert!(
            der.windows(4).any(|window| window == lan_octets),
            "certificate SANs must cover the LAN address"
        );
        assert!(
            der.windows(b"hyz-things.local".len())
                .any(|window| window == b"hyz-things.local"),
            "certificate SANs must cover the device hostname"
        );

        std::fs::remove_dir_all(&directory).ok();
    }

    #[test]
    fn generated_certificate_covers_the_public_ipv6_address() {
        let directory = std::env::temp_dir().join(format!(
            "hyz-things-tls-ipv6-san-test-{}",
            std::process::id()
        ));
        let certificate_path = directory.join(CERTIFICATE_FILE);
        let private_key_path = directory.join(PRIVATE_KEY_FILE);
        let public_ipv6 = "240e:380:4308:da10:7c0d:6ff:fec7:143"
            .parse::<Ipv6Addr>()
            .unwrap();
        generate_certificate(&certificate_path, &private_key_path, Some(public_ipv6))
            .expect("certificate generation must succeed");

        let pem = std::fs::read_to_string(&certificate_path).expect("certificate PEM");
        let certificate = CertificateDer::from_pem_slice(pem.as_bytes())
            .expect("generated certificate must parse");
        assert!(
            certificate
                .as_ref()
                .windows(16)
                .any(|window| window == public_ipv6.octets()),
            "certificate SANs must cover the public IPv6 address"
        );

        std::fs::remove_dir_all(&directory).ok();
    }

    #[test]
    fn persisted_certificate_tracks_public_ipv6_changes_without_rotating_on_same_address() {
        let directory = std::env::temp_dir().join(format!(
            "hyz-things-tls-ipv6-refresh-test-{}",
            std::process::id()
        ));
        let first_address = "240e:380:4308:da10:7c0d:6ff:fec7:143"
            .parse::<Ipv6Addr>()
            .unwrap();
        let next_address = "240e:380:4308:da10:7c0d:6ff:fec7:144"
            .parse::<Ipv6Addr>()
            .unwrap();

        let first = load_or_generate_in(&directory, Some(first_address), None)
            .expect("generate certificate for the first address");
        drop(first);
        let certificate_path = directory.join(CERTIFICATE_FILE);
        let first_certificate = fs::read(&certificate_path).expect("first certificate");
        let same = load_or_generate_in(&directory, Some(first_address), None)
            .expect("reuse certificate for the same address");
        drop(same);
        assert_eq!(
            fs::read(&certificate_path).expect("reused certificate"),
            first_certificate
        );

        let refreshed = load_or_generate_in(&directory, Some(next_address), None)
            .expect("refresh certificate for the new address");
        drop(refreshed);
        assert_ne!(
            fs::read(&certificate_path).expect("refreshed certificate"),
            first_certificate
        );
        assert_eq!(
            fs::read_to_string(directory.join(IPV6_SAN_FILE))
                .expect("IPv6 SAN marker")
                .trim(),
            next_address.to_string()
        );

        fs::remove_dir_all(&directory).ok();
    }

    #[tokio::test]
    async fn managed_identity_is_selected_for_the_public_hostname() {
        let directory = test_directory("managed-sni");
        drop(load_or_generate_in(&directory, None, None).expect("generate self-signed identity"));
        let managed = write_managed_identity(&directory, "things.hyzz.cloud");
        let self_signed = read_first_certificate(&directory.join(CERTIFICATE_FILE));

        let acceptor = load_or_generate_in(&directory, None, Some("things.hyzz.cloud"))
            .expect("load both identities");

        let chain = handshake_peer_chain(
            acceptor.clone(),
            ServerName::try_from("things.hyzz.cloud".to_owned()).expect("managed server name"),
        )
        .await;
        assert_eq!(chain.len(), 1);
        assert_eq!(chain[0].as_ref(), managed.as_ref());

        let chain = handshake_peer_chain(
            acceptor.clone(),
            ServerName::try_from("hyz-things.local".to_owned()).expect("LAN server name"),
        )
        .await;
        assert_eq!(chain[0].as_ref(), self_signed.as_ref());

        let chain =
            handshake_peer_chain(acceptor, ServerName::from(IpAddr::V4(Ipv4Addr::LOCALHOST))).await;
        assert_eq!(chain[0].as_ref(), self_signed.as_ref());

        fs::remove_dir_all(&directory).ok();
    }

    #[tokio::test]
    async fn managed_identity_serves_the_full_certificate_chain() {
        let directory = test_directory("managed-chain");
        drop(load_or_generate_in(&directory, None, None).expect("generate self-signed identity"));
        let leaf = write_managed_identity(&directory, "things.hyzz.cloud");
        let (intermediate_pem, intermediate) = extra_certificate("intermediate.invalid");
        let chain_path = directory.join(MANAGED_CERTIFICATE_FILE);
        let mut chain = fs::read_to_string(&chain_path).expect("managed certificate PEM");
        chain.push_str(&intermediate_pem);
        fs::write(&chain_path, chain).expect("write managed certificate chain");

        let acceptor = load_or_generate_in(&directory, None, Some("things.hyzz.cloud"))
            .expect("load managed chain");
        let served = handshake_peer_chain(
            acceptor,
            ServerName::try_from("things.hyzz.cloud".to_owned()).expect("managed server name"),
        )
        .await;

        assert_eq!(served.len(), 2, "the intermediate must be served");
        assert_eq!(served[0].as_ref(), leaf.as_ref());
        assert_eq!(served[1].as_ref(), intermediate.as_ref());

        fs::remove_dir_all(&directory).ok();
    }

    #[tokio::test]
    async fn managed_identity_with_a_mismatched_key_falls_back_to_self_signed() {
        let directory = test_directory("managed-mismatch");
        drop(load_or_generate_in(&directory, None, None).expect("generate self-signed identity"));
        let managed = write_managed_identity(&directory, "things.hyzz.cloud");
        let unrelated_key = rcgen::KeyPair::generate().expect("generate unrelated key");
        let key_path = directory.join(MANAGED_PRIVATE_KEY_FILE);
        fs::write(&key_path, unrelated_key.serialize_pem()).expect("write unrelated key");
        fs::set_permissions(&key_path, fs::Permissions::from_mode(0o600))
            .expect("restrict unrelated key");
        let self_signed = read_first_certificate(&directory.join(CERTIFICATE_FILE));

        let acceptor = load_or_generate_in(&directory, None, Some("things.hyzz.cloud"))
            .expect("fall back to the self-signed identity");
        let chain = handshake_peer_chain(
            acceptor,
            ServerName::try_from("things.hyzz.cloud".to_owned()).expect("managed server name"),
        )
        .await;

        assert_ne!(chain[0].as_ref(), managed.as_ref());
        assert_eq!(chain[0].as_ref(), self_signed.as_ref());

        fs::remove_dir_all(&directory).ok();
    }

    #[test]
    fn managed_identity_is_not_replaced_when_public_ipv6_changes() {
        let directory = test_directory("managed-ipv6");
        let first_address = "240e:380:4308:da10:7c0d:6ff:fec7:143"
            .parse::<Ipv6Addr>()
            .unwrap();
        let next_address = "240e:380:4308:da10:7c0d:6ff:fec7:144"
            .parse::<Ipv6Addr>()
            .unwrap();

        drop(
            load_or_generate_in(&directory, Some(first_address), None)
                .expect("generate self-signed identity"),
        );
        write_managed_identity(&directory, "things.hyzz.cloud");
        let managed_path = directory.join(MANAGED_CERTIFICATE_FILE);
        let managed = fs::read(&managed_path).expect("managed certificate");
        let self_signed_path = directory.join(CERTIFICATE_FILE);
        let self_signed = fs::read(&self_signed_path).expect("self-signed certificate");

        drop(
            load_or_generate_in(&directory, Some(next_address), Some("things.hyzz.cloud"))
                .expect("refresh the self-signed identity"),
        );

        assert_eq!(
            fs::read(&managed_path).expect("managed certificate after refresh"),
            managed,
            "the managed identity must never be rewritten"
        );
        assert_ne!(
            fs::read(&self_signed_path).expect("self-signed certificate after refresh"),
            self_signed,
            "the self-signed identity must still track the public IPv6"
        );

        fs::remove_dir_all(&directory).ok();
    }

    #[derive(Debug)]
    struct SkipServerVerification(Arc<tokio_rustls::rustls::crypto::CryptoProvider>);

    impl SkipServerVerification {
        fn new() -> Arc<Self> {
            Arc::new(Self(Arc::new(
                tokio_rustls::rustls::crypto::ring::default_provider(),
            )))
        }
    }

    impl tokio_rustls::rustls::client::danger::ServerCertVerifier for SkipServerVerification {
        fn verify_server_cert(
            &self,
            _end_entity: &CertificateDer<'_>,
            _intermediates: &[CertificateDer<'_>],
            _server_name: &tokio_rustls::rustls::pki_types::ServerName<'_>,
            _ocsp: &[u8],
            _now: tokio_rustls::rustls::pki_types::UnixTime,
        ) -> Result<
            tokio_rustls::rustls::client::danger::ServerCertVerified,
            tokio_rustls::rustls::Error,
        > {
            Ok(tokio_rustls::rustls::client::danger::ServerCertVerified::assertion())
        }

        fn verify_tls12_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &tokio_rustls::rustls::DigitallySignedStruct,
        ) -> Result<
            tokio_rustls::rustls::client::danger::HandshakeSignatureValid,
            tokio_rustls::rustls::Error,
        > {
            tokio_rustls::rustls::crypto::verify_tls12_signature(
                message,
                cert,
                dss,
                &self.0.signature_verification_algorithms,
            )
        }

        fn verify_tls13_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &tokio_rustls::rustls::DigitallySignedStruct,
        ) -> Result<
            tokio_rustls::rustls::client::danger::HandshakeSignatureValid,
            tokio_rustls::rustls::Error,
        > {
            tokio_rustls::rustls::crypto::verify_tls13_signature(
                message,
                cert,
                dss,
                &self.0.signature_verification_algorithms,
            )
        }

        fn supported_verify_schemes(&self) -> Vec<tokio_rustls::rustls::SignatureScheme> {
            self.0.signature_verification_algorithms.supported_schemes()
        }
    }

    fn test_acceptor() -> TlsAcceptor {
        let key_pair = rcgen::KeyPair::generate().expect("generate test key");
        let params = rcgen::CertificateParams::new(vec!["localhost".to_owned()])
            .expect("create test certificate parameters");
        let certificate = params
            .self_signed(&key_pair)
            .expect("create test certificate");
        let private_key =
            PrivateKeyDer::try_from(key_pair.serialize_der()).expect("serialize test private key");
        let identity = certified_key(vec![certificate.der().clone()], private_key)
            .expect("build test TLS identity");
        build_acceptor(identity, None, None).expect("create test TLS acceptor")
    }

    #[tokio::test]
    async fn incomplete_tls_handshake_does_not_block_later_client() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test listener");
        let address = listener.local_addr().expect("read test listener address");
        let accept_task = tokio::spawn(async move {
            let mut listener = TlsListener::new(listener, test_acceptor());
            listener.accept().await
        });

        let stalled = tokio::net::TcpStream::connect(address)
            .await
            .expect("connect stalled client");
        tokio::time::sleep(Duration::from_millis(25)).await;

        let client_config = tokio_rustls::rustls::ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(SkipServerVerification::new())
            .with_no_client_auth();
        let connector = tokio_rustls::TlsConnector::from(Arc::new(client_config));
        let client_stream = tokio::net::TcpStream::connect(address)
            .await
            .expect("connect valid client");
        let client_peer = client_stream
            .local_addr()
            .expect("read valid client address");
        let server_name =
            tokio_rustls::rustls::pki_types::ServerName::try_from("localhost".to_owned())
                .expect("create server name");
        let _client_tls = tokio::time::timeout(
            Duration::from_secs(1),
            connector.connect(server_name, client_stream),
        )
        .await
        .expect("valid client handshake must not wait for stalled client")
        .expect("valid client handshake");

        let (_server_tls, peer) = tokio::time::timeout(Duration::from_secs(1), accept_task)
            .await
            .expect("server must accept valid client")
            .expect("server accept task");
        assert_eq!(peer, client_peer);
        drop(stalled);
    }
}
