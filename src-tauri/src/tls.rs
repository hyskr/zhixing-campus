use rustls::{
    client::{
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        WebPkiServerVerifier,
    },
    crypto::{ring, CryptoProvider},
    ClientConfig, DigitallySignedStruct, Error, RootCertStore, SignatureScheme,
};
use rustls_pki_types::{CertificateDer, ServerName, UnixTime};
use std::sync::{Arc, LazyLock, Mutex};

// https://cacerts.digicert.com/GeoTrustG2TLSCNRSA4096SHA2562022CA1.crt
const GEOTRUST_CA: CertificateDer<'static> =
    CertificateDer::from_slice(include_bytes!("certs/geotrust-g2-tls-cn-ca1.der"));
const CACHE_LIMIT: usize = 8;

fn is_bjtu_host(name: &ServerName<'_>) -> bool {
    let ServerName::DnsName(dns) = name else {
        return false;
    };
    let host = dns.as_ref().trim_end_matches('.').to_ascii_lowercase();
    host == "bjtu.edu.cn" || host.ends_with(".bjtu.edu.cn")
}

#[derive(Debug)]
struct CampusCertVerifier {
    inner: Arc<dyn ServerCertVerifier>,
    cached: Mutex<Vec<CertificateDer<'static>>>,
}

impl CampusCertVerifier {
    fn new(roots: RootCertStore, provider: Arc<CryptoProvider>) -> Self {
        let inner = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider)
            .build()
            .expect("campus TLS requires trusted roots and signature algorithms");
        Self {
            inner,
            cached: Mutex::default(),
        }
    }
}

impl ServerCertVerifier for CampusCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let original = self.inner.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        );
        if !is_bjtu_host(server_name) {
            return original;
        }
        match original {
            Ok(verified) => {
                if !intermediates.is_empty() {
                    let mut cached = self.cached.lock().unwrap();
                    for cert in intermediates {
                        if !cached.contains(cert) {
                            if cached.len() == CACHE_LIMIT {
                                cached.remove(0);
                            }
                            cached.push(cert.clone().into_owned());
                        }
                    }
                }
                Ok(verified)
            }
            Err(original) => {
                let mut completed = intermediates.to_vec();
                {
                    let cached = self.cached.lock().unwrap();
                    for cert in std::iter::once(&GEOTRUST_CA).chain(cached.iter()) {
                        if !completed.contains(cert) {
                            completed.push(cert.clone());
                        }
                    }
                }
                if completed.len() == intermediates.len() {
                    return Err(original);
                }
                self.inner
                    .verify_server_cert(end_entity, &completed, server_name, ocsp_response, now)
                    .map_err(|_| original)
            }
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

fn campus_tls_config() -> ClientConfig {
    let provider = Arc::new(ring::default_provider());
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    #[cfg(not(target_os = "android"))]
    roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    let verifier = CampusCertVerifier::new(roots, provider.clone());
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("ring supports TLS 1.2 and 1.3")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    config
}

pub(crate) fn campus_client_builder() -> reqwest::ClientBuilder {
    static CONFIG: LazyLock<ClientConfig> = LazyLock::new(campus_tls_config);
    reqwest::Client::builder().use_preconfigured_tls(CONFIG.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls_pki_types::pem::PemObject;
    use sha2::{Digest, Sha256};
    use std::time::Duration;

    // wan300/bjtu_mis_Android @ ce454267, fixtures/tls/mis_leaf_and_root.pem
    fn fixture() -> (CertificateDer<'static>, RootCertStore) {
        let mut certs = CertificateDer::pem_slice_iter(include_bytes!(
            "../tests/fixtures/mis_leaf_and_root.pem"
        ));
        let leaf = certs.next().unwrap().unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(certs.next().unwrap().unwrap()).unwrap();
        assert!(certs.next().is_none());
        (leaf, roots)
    }

    const NOV_29_2026: u64 = 1795910400;
    fn verify(
        verifier: &CampusCertVerifier,
        host: &str,
        chain: &[CertificateDer<'_>],
        time: u64,
    ) -> Result<ServerCertVerified, Error> {
        verifier.verify_server_cert(
            &fixture().0,
            chain,
            &ServerName::try_from(host).unwrap(),
            &[],
            UnixTime::since_unix_epoch(Duration::from_secs(time)),
        )
    }

    #[test]
    fn bundled_ca_completes_real_mis_leaf_to_digicert_global_root_g2() {
        let fingerprint = format!("{:x}", Sha256::digest(GEOTRUST_CA.as_ref()));
        assert_eq!(
            fingerprint,
            "05dc9edc0fddfa975a1432ef806ec780078b5362ad45af76db15c907630db25d"
        );
        let verifier = CampusCertVerifier::new(fixture().1, Arc::new(ring::default_provider()));
        let host = "mis.bjtu.edu.cn";
        let time = UnixTime::since_unix_epoch(Duration::from_secs(NOV_29_2026));
        assert!(verifier
            .inner
            .verify_server_cert(
                &fixture().0,
                &[],
                &ServerName::try_from(host).unwrap(),
                &[],
                time
            )
            .is_err());
        verify(&verifier, host, &[], NOV_29_2026).unwrap();
        assert!(verifier.cached.lock().unwrap().is_empty());
        for _ in 0..2 {
            verify(&verifier, host, &[GEOTRUST_CA], NOV_29_2026).unwrap();
        }
        assert_eq!(*verifier.cached.lock().unwrap(), [GEOTRUST_CA]);
    }

    #[test]
    fn completion_preserves_trust_hostname_and_expiry_checks() {
        let (_, roots) = fixture();
        let mut unrelated = RootCertStore::empty();
        unrelated.extend(
            webpki_roots::TLS_SERVER_ROOTS
                .iter()
                .filter(|anchor| !roots.roots.contains(anchor))
                .cloned(),
        );
        let verifier = CampusCertVerifier::new(unrelated, Arc::new(ring::default_provider()));
        assert!(verify(&verifier, "mis.bjtu.edu.cn", &[], NOV_29_2026).is_err());
        let verifier = CampusCertVerifier::new(roots, Arc::new(ring::default_provider()));
        assert!(verify(&verifier, "mis.bjtu.edu.cn", &[], 1812153600).is_err()); // 2027-06-05 UTC
        for host in [
            "example.com",
            "mis.bjtu.edu.cn.example.com",
            "notbjtu.edu.cn",
            "127.0.0.1",
        ] {
            assert!(!is_bjtu_host(&ServerName::try_from(host).unwrap()));
            assert!(verify(&verifier, host, &[], NOV_29_2026).is_err());
        }
        for host in ["bjtu.edu.cn", "MIS.BJTU.EDU.CN."] {
            assert!(is_bjtu_host(&ServerName::try_from(host).unwrap()));
        }
    }
}
