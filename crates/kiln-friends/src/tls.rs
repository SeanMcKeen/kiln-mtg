//! Standard Rustls verification against exactly the supplied private CA.
use crate::{Error, Result};
use rustls::{ClientConfig, RootCertStore, pki_types::CertificateDer};
use sha2::{Digest, Sha256};
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
};
pub fn fingerprint(certificate: &[u8]) -> String {
    format!("{:x}", Sha256::digest(certificate))
}
pub fn validate_address(address: SocketAddr) -> Result<()> {
    let invalid = address.ip().is_unspecified()
        || address.ip().is_multicast()
        || matches!(address.ip(),IpAddr::V4(ip) if ip.is_broadcast())
        || matches!(address,SocketAddr::V6(ip) if ip.scope_id()!=0);
    if invalid {
        return Err(Error::Invalid(
            "choose one unicast or loopback IP address; wildcard/scoped addresses are unavailable",
        ));
    }
    Ok(())
}
pub fn client_config(certificate: &[u8], expected_sha256: &str) -> Result<Arc<ClientConfig>> {
    if certificate.is_empty()
        || certificate.len() > 16384
        || fingerprint(certificate) != expected_sha256
    {
        return Err(Error::Invalid("host certificate pin does not match"));
    }
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(certificate.to_vec()))
        .map_err(|_| Error::Invalid("invalid host root certificate"))?;
    let mut config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|_| Error::Invalid("TLS configuration unavailable"))?
            .with_root_certificates(roots)
            .with_no_client_auth();
    config.enable_early_data = false;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}
#[cfg(feature = "host")]
pub struct HostIdentity {
    pub root_certificate: Vec<u8>,
    pub root_sha256: String,
    pub config: Arc<rustls::ServerConfig>,
}
#[cfg(feature = "host")]
impl std::fmt::Debug for HostIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HostIdentity([PRIVATE KEYS REDACTED])")
    }
}
#[cfg(feature = "host")]
impl HostIdentity {
    pub fn generate(address: IpAddr) -> Result<Self> {
        use rcgen::{
            BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer,
            KeyPair, KeyUsagePurpose, SanType,
        };
        let now = time::OffsetDateTime::now_utc();
        let mut ca = CertificateParams::default();
        ca.not_before = now - time::Duration::minutes(5);
        ca.not_after = now + time::Duration::days(1825);
        ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        ca.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        ca.distinguished_name
            .push(DnType::CommonName, "Kiln private host root");
        let root_key =
            KeyPair::generate().map_err(|_| Error::Invalid("host key generation failed"))?;
        let root = ca
            .self_signed(&root_key)
            .map_err(|_| Error::Invalid("host root generation failed"))?;
        let issuer = Issuer::new(ca, root_key);
        let mut leaf = CertificateParams::default();
        leaf.not_before = now - time::Duration::minutes(5);
        leaf.not_after = now + time::Duration::days(30);
        leaf.subject_alt_names = vec![SanType::IpAddress(address)];
        leaf.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        leaf.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        leaf.distinguished_name
            .push(DnType::CommonName, "Kiln private LAN host");
        let leaf_key =
            KeyPair::generate().map_err(|_| Error::Invalid("host key generation failed"))?;
        let leaf = leaf
            .signed_by(&leaf_key, &issuer)
            .map_err(|_| Error::Invalid("host certificate generation failed"))?;
        let root_certificate = root.der().to_vec();
        let root_sha256 = fingerprint(&root_certificate);
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(leaf_key.serialize_der()).into();
        let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| Error::Invalid("TLS configuration unavailable"))?
        .with_no_client_auth()
        .with_single_cert(vec![leaf.der().clone(), root.der().clone()], key)
        .map_err(|_| Error::Invalid("TLS identity unavailable"))?;
        config.max_early_data_size = 0;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Self {
            root_certificate,
            root_sha256,
            config: Arc::new(config),
        })
    }
}
