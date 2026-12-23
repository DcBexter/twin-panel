use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, RootCertStore, SignatureScheme, Stream};
use sha2::{Digest, Sha256};
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, Mutex, OnceLock};

/// The one crypto library for FTPS and updates. Named wherever TLS starts: with two in the program rustls would stop it.
// ponytail: ring lacks the post-quantum key exchange, which is all the deprecation says; aws-lc-rs has it, but
// brings a C build along. Switch once ring is dropped from rustls.
#[allow(deprecated)]
pub fn crypto() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// What a connection trusts beyond the certificate stores, and how it proves who it is itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Trust {
    /// SHA-256 (hex) of the one certificate the person accepted for this server; then no other one counts
    pub pin: Option<String>,
    /// PEM files: the own certificate and its private key ("" = the key is in the same file)
    pub cert: String,
    pub key: String,
}

/// Why a server certificate was turned down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Why {
    /// nobody the system trusts signed it (self-signed, or a private authority)
    Issuer,
    Name,
    Time,
    /// not the certificate that was accepted before
    Changed,
    Other,
}

/// The certificate that ended a connection. The window shows it and can accept it.
#[derive(Clone, Debug)]
pub struct BadCert {
    pub print: String,
    pub why: Why,
}

impl std::fmt::Display for BadCert {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FTPS: certificate not trusted ({:?}), SHA-256 {}", self.why, self.print)
    }
}

impl std::error::Error for BadCert {}

impl BadCert {
    /// The certificate behind an error of a connection, if that was the reason.
    pub fn of(e: &io::Error) -> Option<BadCert> {
        e.get_ref()?.downcast_ref::<BadCert>().cloned()
    }
}

/// The usual check, or - once a certificate was accepted for the server - a comparison with exactly that one.
#[derive(Debug)]
struct Check {
    usual: Arc<WebPkiServerVerifier>,
    pin: Option<String>,
    bad: Mutex<Option<BadCert>>,
}

impl Check {
    fn refuse(&self, print: String, why: Why, e: rustls::Error) -> rustls::Error {
        *self.bad.lock().unwrap_or_else(|p| p.into_inner()) = Some(BadCert { print, why });
        e
    }
}

impl ServerCertVerifier for Check {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        name: &ServerName<'_>,
        ocsp: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        use rustls::CertificateError as E;
        let print: String = Sha256::digest(cert).iter().map(|b| format!("{b:02x}")).collect();
        if let Some(pin) = &self.pin {
            return match pin.eq_ignore_ascii_case(&print) {
                true => Ok(ServerCertVerified::assertion()),
                false => Err(self.refuse(print, Why::Changed, E::ApplicationVerificationFailure.into())),
            };
        }
        self.usual.verify_server_cert(cert, chain, name, ocsp, now).map_err(|e| {
            let why = match &e {
                rustls::Error::InvalidCertificate(c) => match c {
                    E::UnknownIssuer => Why::Issuer,
                    E::NotValidForName | E::NotValidForNameContext { .. } => Why::Name,
                    E::Expired | E::ExpiredContext { .. } | E::NotValidYet | E::NotValidYetContext { .. } => Why::Time,
                    _ => Why::Other,
                },
                _ => Why::Other,
            };
            self.refuse(print, why, e)
        })
    }

    // that the server holds the key of its certificate is checked in every case
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.usual.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.usual.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.usual.supported_verify_schemes()
    }
}

/// The certificates trusted: the built-in ones and the system's, where companies add their own. Read once.
fn roots() -> RootCertStore {
    static ROOTS: OnceLock<RootCertStore> = OnceLock::new();
    let read = || {
        let mut roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        // entries the system lists but nobody can read are skipped
        for cert in rustls_native_certs::load_native_certs().certs {
            let _ = roots.add(cert);
        }
        roots
    };
    ROOTS.get_or_init(read).clone()
}

/// The own certificate with its key, from PEM files.
fn identity(trust: &Trust) -> io::Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)> {
    let said = |file: &str, e: String| io::Error::other(format!("{file}: {e}"));
    let read = |file: &str| std::fs::read(file).map_err(|e| said(file, e.to_string()));
    let certs = CertificateDer::pem_slice_iter(&read(&trust.cert)?)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| said(&trust.cert, e.to_string()))?;
    if certs.is_empty() {
        return Err(said(&trust.cert, "no PEM certificate in this file".into()));
    }
    let file = if trust.key.is_empty() { &trust.cert } else { &trust.key };
    let key = PrivateKeyDer::from_pem_slice(&zeroize::Zeroizing::new(read(file)?))
        .map_err(|_| said(file, "no unencrypted PEM key in this file".into()))?;
    Ok((certs, key))
}

/// One verified server identity and session cache for control and data connections.
pub(super) struct Security {
    name: ServerName<'static>,
    config: Arc<ClientConfig>,
    check: Arc<Check>,
}

impl Security {
    pub(super) fn new(host: &str, trust: &Trust) -> io::Result<Self> {
        Self::with_roots(host, roots(), trust)
    }

    pub(super) fn with_roots(host: &str, roots: RootCertStore, trust: &Trust) -> io::Result<Self> {
        let usual =
            WebPkiServerVerifier::builder_with_provider(Arc::new(roots), crypto()).build().map_err(io::Error::other)?;
        let check = Arc::new(Check { usual, pin: trust.pin.clone(), bad: Mutex::new(None) });
        let config = ClientConfig::builder_with_provider(crypto())
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?
            .dangerous()
            .with_custom_certificate_verifier(check.clone());
        let config = if trust.cert.is_empty() {
            config.with_no_client_auth()
        } else {
            let (certs, key) = identity(trust)?;
            config.with_client_auth_cert(certs, key).map_err(io::Error::other)?
        };
        let name = ServerName::try_from(host.to_owned()).map_err(io::Error::other)?;
        Ok(Self { name, config: Arc::new(config), check })
    }

    /// The error of a handshake, with the certificate in it when that was turned down.
    fn told(&self, e: io::Error) -> io::Error {
        match self.check.bad.lock().unwrap_or_else(|p| p.into_inner()).take() {
            Some(bad) => io::Error::other(bad),
            None => e,
        }
    }
}

pub(super) struct Channel {
    pub(super) socket: TcpStream,
    tls: Option<Box<ClientConnection>>,
}

impl Channel {
    pub(super) fn plain(socket: TcpStream) -> Self {
        Self { socket, tls: None }
    }

    pub(super) fn secure(&mut self, security: &Security) -> io::Result<()> {
        let mut tls =
            ClientConnection::new(security.config.clone(), security.name.clone()).map_err(io::Error::other)?;
        while tls.is_handshaking() {
            tls.complete_io(&mut self.socket).map_err(|e| security.told(e))?;
        }
        self.tls = Some(Box::new(tls));
        Ok(())
    }

    pub(super) fn finish(&mut self) -> io::Result<()> {
        if let Some(tls) = self.tls.as_mut() {
            tls.send_close_notify();
            while tls.wants_write() {
                tls.write_tls(&mut self.socket)?;
            }
            // Read the peer's final TLS records, including session tickets. Closing
            // with unread data can reset the socket before the upload arrives.
            self.socket.shutdown(std::net::Shutdown::Write)?;
            let mut end = [0; 1];
            if self.read(&mut end)? != 0 {
                return Err(io::Error::other("FTPS: unexpected data after upload"));
            }
        }
        self.socket.flush()
    }
}

impl Read for Channel {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match &mut self.tls {
            Some(tls) => Stream::new(tls.as_mut(), &mut self.socket).read(buffer),
            None => self.socket.read(buffer),
        }
    }
}

impl Write for Channel {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        match &mut self.tls {
            Some(tls) => Stream::new(tls.as_mut(), &mut self.socket).write(buffer),
            None => self.socket.write(buffer),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.tls {
            Some(tls) => Stream::new(tls.as_mut(), &mut self.socket).flush(),
            None => self.socket.flush(),
        }
    }
}
