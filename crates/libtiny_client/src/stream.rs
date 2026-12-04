use lazy_static::lazy_static;
use std::{
    net::SocketAddr,
    pin::Pin,
    task::{Context, Poll},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpStream,
};

// Rustls remains the default backend when both features are enabled.
#[cfg(all(feature = "tls-native", not(feature = "tls-rustls")))]
use tokio_native_tls::TlsStream;
#[cfg(feature = "tls-rustls")]
use tokio_rustls::client::TlsStream;

#[cfg(all(feature = "tls-native", not(feature = "tls-rustls")))]
lazy_static! {
    static ref TLS_CONNECTOR: tokio_native_tls::TlsConnector = tls_connector(None);
}

#[cfg(all(feature = "tls-native", not(feature = "tls-rustls")))]
fn tls_connector(pem: Option<&Vec<u8>>) -> tokio_native_tls::TlsConnector {
    use native_tls::Identity;

    let mut builder = native_tls::TlsConnector::builder();
    if let Some(pem) = pem {
        let identity = Identity::from_pkcs8(pem, pem).expect("X509 Cert and private key");
        builder.identity(identity);
    }
    tokio_native_tls::TlsConnector::from(builder.build().unwrap())
}

#[cfg(feature = "tls-rustls")]
lazy_static! {
    static ref TLS_CONNECTOR: tokio_rustls::TlsConnector = tls_connector(None);
}

#[cfg(feature = "tls-rustls")]
fn native_certs() -> rustls_native_certs::CertificateResult {
    use std::path::Path;

    if let Some(file) = std::env::var_os("SSL_CERT_FILE") {
        return rustls_native_certs::load_certs_from_paths(Some(Path::new(&file)), None);
    }

    // The legacy Unix loader selected a single system bundle.
    #[cfg(all(unix, not(target_os = "macos")))]
    return rustls_native_certs::load_certs_from_paths(
        openssl_probe::probe().cert_file.as_deref(),
        None,
    );

    #[cfg(not(all(unix, not(target_os = "macos"))))]
    rustls_native_certs::load_native_certs()
}

#[cfg(feature = "tls-rustls")]
fn tls_connector(sasl: Option<&Vec<u8>>) -> tokio_rustls::TlsConnector {
    use tokio_rustls::rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, pem::PemObject};
    use tokio_rustls::rustls::{ClientConfig, RootCertStore};

    let mut roots = RootCertStore::empty();
    for cert in native_certs().expect("could not load platform certs") {
        roots.add(cert).unwrap();
    }

    let builder = ClientConfig::builder().with_root_certificates(roots);

    let config = if let Some(pem) = sasl {
        let cert = CertificateDer::pem_slice_iter(pem)
            .collect::<Result<Vec<_>, _>>()
            .expect("Could not parse PKCS8 PEM")
            .pop()
            .expect("Cert PEM must have at least one cert");

        let key = PrivatePkcs8KeyDer::pem_slice_iter(pem)
            .collect::<Result<Vec<_>, _>>()
            .expect("Could not parse PKCS8 PEM")
            .pop()
            .expect("Cert PEM must have at least one private key");

        builder
            .with_client_auth_cert(vec![cert], key.into())
            .expect("Client auth cert")
    } else {
        builder.with_no_client_auth()
    };
    tokio_rustls::TlsConnector::from(std::sync::Arc::new(config))
}

// We box the fields to reduce type size. Without boxing the type size is 64 with native-tls and
// 1288 with native-tls. With boxing it's 16 in both. More importantly, there's a large size
// difference between the variants when using rustls, see #189.
pub(crate) enum Stream {
    TcpStream(Box<TcpStream>),
    TlsStream(Box<TlsStream<TcpStream>>),
}

#[cfg(all(feature = "tls-native", not(feature = "tls-rustls")))]
pub(crate) type TlsError = native_tls::Error;
#[cfg(feature = "tls-rustls")]
pub(crate) type TlsError = tokio_rustls::rustls::Error;

pub(crate) enum StreamError {
    TlsError(TlsError),
    IoError(std::io::Error),
}

impl From<TlsError> for StreamError {
    fn from(err: TlsError) -> Self {
        StreamError::TlsError(err)
    }
}

impl From<std::io::Error> for StreamError {
    fn from(err: std::io::Error) -> Self {
        StreamError::IoError(err)
    }
}

impl Stream {
    pub(crate) async fn new_tcp(addr: SocketAddr) -> Result<Stream, StreamError> {
        Ok(Stream::TcpStream(TcpStream::connect(addr).await?.into()))
    }

    #[cfg(all(feature = "tls-native", not(feature = "tls-rustls")))]
    pub(crate) async fn new_tls(
        addr: SocketAddr,
        host_name: &str,
        sasl: Option<&Vec<u8>>,
    ) -> Result<Stream, StreamError> {
        let tcp_stream = TcpStream::connect(addr).await?;
        // If SASL EXTERNAL is enabled create a new TLS connector with client auth cert
        let tls_stream = if sasl.is_some() {
            tls_connector(sasl).connect(host_name, tcp_stream).await?
        } else {
            TLS_CONNECTOR.connect(host_name, tcp_stream).await?
        };
        Ok(Stream::TlsStream(tls_stream.into()))
    }

    #[cfg(feature = "tls-rustls")]
    pub(crate) async fn new_tls(
        addr: SocketAddr,
        host_name: &str,
        sasl: Option<&Vec<u8>>,
    ) -> Result<Stream, StreamError> {
        use tokio_rustls::rustls::pki_types::ServerName;

        let tcp_stream = TcpStream::connect(addr).await?;
        let name = ServerName::try_from(host_name).unwrap().to_owned();
        // If SASL EXTERNAL is enabled create a new TLS connector with client auth cert
        let tls_stream = if sasl.is_some() {
            tls_connector(sasl).connect(name, tcp_stream).await?
        } else {
            TLS_CONNECTOR.connect(name, tcp_stream).await?
        };
        Ok(Stream::TlsStream(tls_stream.into()))
    }
}

//
// Boilerplate
//

impl AsyncRead for Stream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context,
        buf: &mut ReadBuf,
    ) -> Poll<Result<(), std::io::Error>> {
        match *self {
            Stream::TcpStream(ref mut tcp_stream) => Pin::new(tcp_stream).poll_read(cx, buf),
            Stream::TlsStream(ref mut tls_stream) => Pin::new(tls_stream).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context,
        buf: &[u8],
    ) -> Poll<Result<usize, std::io::Error>> {
        match *self {
            Stream::TcpStream(ref mut tcp_stream) => Pin::new(tcp_stream).poll_write(cx, buf),
            Stream::TlsStream(ref mut tls_stream) => Pin::new(tls_stream).poll_write(cx, buf),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context) -> Poll<Result<(), std::io::Error>> {
        match *self {
            Stream::TcpStream(ref mut tcp_stream) => Pin::new(tcp_stream).poll_flush(cx),
            Stream::TlsStream(ref mut tls_stream) => Pin::new(tls_stream).poll_flush(cx),
        }
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut Context,
    ) -> Poll<Result<(), std::io::Error>> {
        match *self {
            Stream::TcpStream(ref mut tcp_stream) => Pin::new(tcp_stream).poll_shutdown(cx),
            Stream::TlsStream(ref mut tls_stream) => Pin::new(tls_stream).poll_shutdown(cx),
        }
    }
}
