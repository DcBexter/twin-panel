use rustls::{pki_types::ServerName, ClientConfig, ClientConnection, RootCertStore, Stream};
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;

/// The one crypto library for FTPS and updates. Named wherever TLS starts: with two in the program rustls would stop it.
// ponytail: ring lacks the post-quantum key exchange, which is all the deprecation says; aws-lc-rs has it, but
// brings a C build along. Switch once ring is dropped from rustls.
#[allow(deprecated)]
pub fn crypto() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// One verified server identity and session cache for control and data connections.
pub(super) struct Security {
    name: ServerName<'static>,
    config: Arc<ClientConfig>,
}

impl Security {
    pub(super) fn new(host: &str) -> io::Result<Self> {
        let mut roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        // the system's store too: companies add their own roots there. Unreadable entries are skipped.
        for cert in rustls_native_certs::load_native_certs().certs {
            let _ = roots.add(cert);
        }
        Self::with_roots(host, roots)
    }

    pub(super) fn with_roots(host: &str, roots: RootCertStore) -> io::Result<Self> {
        let config = ClientConfig::builder_with_provider(crypto())
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let name = ServerName::try_from(host.to_owned()).map_err(io::Error::other)?;
        Ok(Self { name, config: Arc::new(config) })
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
            tls.complete_io(&mut self.socket)?;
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
