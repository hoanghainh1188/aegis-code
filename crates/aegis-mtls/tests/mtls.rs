//! #664: a listener with `server_config` talks only to a client whose
//! certificate chains to its CA; a client with `client_config` talks only
//! to a host whose certificate chains to its CA and names the host.

use std::path::{Path, PathBuf};

use std::time::{Duration, Instant};

use aegis_mtls::{Limits, MtlsFiles, acceptor, connector, server_name};
use rcgen::{BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair};
use rustls::pki_types::pem::PemObject;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

struct Ca {
    pem: String,
    issuer: Issuer<'static, KeyPair>,
}

fn ca(name: &str) -> Ca {
    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, name);
    let cert = params.self_signed(&key).unwrap();
    Ca {
        pem: cert.pem(),
        issuer: Issuer::new(params, key),
    }
}

/// A leaf of `ca` for `names`, as a server's or a client's.
fn leaf(ca: &Ca, names: &[&str], server: bool) -> (String, String) {
    let key = KeyPair::generate().unwrap();
    let mut params =
        CertificateParams::new(names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>()).unwrap();
    params.extended_key_usages = vec![if server {
        ExtendedKeyUsagePurpose::ServerAuth
    } else {
        ExtendedKeyUsagePurpose::ClientAuth
    }];
    let cert = params.signed_by(&key, &ca.issuer).unwrap();
    (cert.pem(), key.serialize_pem())
}

fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path
}

fn files(dir: &Path, who: &str, (cert, key): (String, String), trusts: &Ca) -> MtlsFiles {
    MtlsFiles {
        cert: write(dir, &format!("{who}.crt"), &cert),
        key: write(dir, &format!("{who}.key"), &key),
        ca: write(dir, &format!("{who}-trusts.crt"), &trusts.pem),
    }
}

/// A directory of this test's own: the tests run at once, and the clock
/// alone (microseconds on macOS) can give two of them the same name.
fn scratch() -> PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "aegis-mtls-{}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// An echo server on `server`'s TLS; its address.
async fn echo(server: &MtlsFiles) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let acceptor = acceptor(server).unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                if let Ok(mut tls) = acceptor.accept(tcp).await {
                    let mut buf = [0u8; 5];
                    if tls.read_exact(&mut buf).await.is_ok() {
                        let _ = tls.write_all(&buf).await;
                    }
                }
            });
        }
    });
    addr
}

/// Whether `client` gets its five bytes back from `addr` as `host`.
async fn talks(addr: std::net::SocketAddr, client: &MtlsFiles, host: &str) -> bool {
    let tcp = TcpStream::connect(addr).await.unwrap();
    let Ok(mut tls) = connector(client)
        .unwrap()
        .connect(server_name(host).unwrap(), tcp)
        .await
    else {
        return false;
    };
    let mut back = [0u8; 5];
    tls.write_all(b"hello").await.is_ok()
        && tls.read_exact(&mut back).await.is_ok()
        && &back == b"hello"
}

#[tokio::test]
async fn only_certificates_of_the_pinned_cas_get_through() {
    let dir = scratch();
    let (workers, hosts, other) = (ca("workers"), ca("hosts"), ca("someone else"));
    let host = files(
        &dir,
        "host",
        leaf(&hosts, &["exec.internal"], true),
        &workers,
    );
    let addr = echo(&host).await;

    let worker = files(&dir, "worker", leaf(&workers, &["worker"], false), &hosts);
    assert!(
        talks(addr, &worker, "exec.internal").await,
        "the worker gets through"
    );

    // A client certificate of another CA: refused.
    let stranger = files(&dir, "stranger", leaf(&other, &["worker"], false), &hosts);
    assert!(!talks(addr, &stranger, "exec.internal").await);

    // No client certificate at all: refused.
    let tcp = TcpStream::connect(addr).await.unwrap();
    let anonymous = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates({
        let mut roots = rustls::RootCertStore::empty();
        for c in rustls::pki_types::CertificateDer::pem_file_iter(&worker.ca).unwrap() {
            roots.add(c.unwrap()).unwrap();
        }
        roots
    })
    .with_no_client_auth();
    let anonymous = tokio_rustls::TlsConnector::from(std::sync::Arc::new(anonymous));
    let refused = match anonymous
        .connect(server_name("exec.internal").unwrap(), tcp)
        .await
    {
        Err(_) => true,
        Ok(mut tls) => {
            // TLS 1.3 reports the refusal on the first read.
            let _ = tls.write_all(b"hello").await;
            let mut back = [0u8; 5];
            tls.read_exact(&mut back).await.is_err()
        }
    };
    assert!(refused, "a client without a certificate is refused");

    // Plain TCP: no answer that is not a TLS alert.
    let mut plain = TcpStream::connect(addr).await.unwrap();
    plain.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
    let mut answer = Vec::new();
    let _ = plain.read_to_end(&mut answer).await;
    assert!(
        !String::from_utf8_lossy(&answer).contains("HTTP/1.1"),
        "{answer:?}"
    );

    // The worker refuses a host of another CA, or under another name.
    let impostor = files(
        &dir,
        "impostor",
        leaf(&other, &["exec.internal"], true),
        &workers,
    );
    let impostor_addr = echo(&impostor).await;
    assert!(!talks(impostor_addr, &worker, "exec.internal").await);
    assert!(!talks(addr, &worker, "other.internal").await);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn certificate_key_and_ca_go_together() {
    assert_eq!(MtlsFiles::from_flags(None, None, None), Ok(None));
    assert!(MtlsFiles::from_flags(Some("c".into()), None, Some("a".into())).is_err());
    let dir = scratch();
    let bad = MtlsFiles {
        cert: write(&dir, "empty.crt", ""),
        key: write(&dir, "empty.key", ""),
        ca: write(&dir, "empty-ca.crt", ""),
    };
    let err = aegis_mtls::server_config(&bad).unwrap_err().to_string();
    assert!(err.contains("empty"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// An echo server on `server`'s TLS through [`aegis_mtls::serve`]; its
/// address.
async fn served_echo(server: &MtlsFiles, limits: Limits) -> std::net::SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let log: fn(std::fmt::Arguments<'_>) = |line| eprintln!("{line}");
    tokio::spawn(aegis_mtls::serve(
        listener,
        acceptor(server).unwrap(),
        limits,
        log,
        |mut tls, _peer| async move {
            let mut buf = [0u8; 5];
            if tls.read_exact(&mut buf).await.is_ok() {
                let _ = tls.write_all(&buf).await;
            }
        },
    ));
    addr
}

/// #867: a client that connects and never starts the handshake is
/// dropped once the handshake time is up, and does not keep the others
/// out: with one connection allowed, the worker gets through after it.
#[tokio::test]
async fn a_client_that_never_shakes_hands_is_dropped_and_the_listener_goes_on() {
    let dir = scratch();
    let (workers, hosts) = (ca("workers"), ca("hosts"));
    let host = files(
        &dir,
        "host",
        leaf(&hosts, &["exec.internal"], true),
        &workers,
    );
    let worker = files(&dir, "worker", leaf(&workers, &["worker"], false), &hosts);
    let handshake = Duration::from_millis(300);
    let addr = served_echo(
        &host,
        Limits {
            handshake,
            connections: 1,
        },
    )
    .await;

    let started = Instant::now();
    let mut silent = TcpStream::connect(addr).await.unwrap();
    let mut rest = Vec::new();
    let closed = tokio::time::timeout(Duration::from_secs(5), silent.read_to_end(&mut rest)).await;
    assert!(closed.is_ok(), "the silent connection is never closed");
    assert!(started.elapsed() >= handshake, "{:?}", started.elapsed());

    // The silent client held the only slot; once it is gone, the worker
    // is served, and served again.
    let _held = TcpStream::connect(addr).await.unwrap();
    for _ in 0..2 {
        let talked = tokio::time::timeout(
            Duration::from_secs(5),
            talks(addr, &worker, "exec.internal"),
        )
        .await;
        assert_eq!(talked, Ok(true));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn listeners_bound_the_handshake_and_their_connections_by_default() {
    let limits = Limits::default();
    assert_eq!(limits.handshake, aegis_mtls::HANDSHAKE_TIMEOUT);
    assert_eq!(limits.connections, aegis_mtls::MAX_CONNECTIONS);
}
