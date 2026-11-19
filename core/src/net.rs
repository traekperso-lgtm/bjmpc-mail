//! Connexions réseau : TCP avec délais, TLS direct ou STARTTLS.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use native_tls::{TlsConnector, TlsStream};

use crate::account::ServerConf;

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
pub const IO_TIMEOUT: Duration = Duration::from_secs(120);

pub fn tcp(host: &str, port: u16) -> Result<TcpStream> {
    let addrs: Vec<_> = (host, port)
        .to_socket_addrs()
        .with_context(|| format!("serveur introuvable : {host}"))?
        .collect();
    let mut last = None;
    for a in addrs {
        match TcpStream::connect_timeout(&a, CONNECT_TIMEOUT) {
            Ok(s) => {
                s.set_read_timeout(Some(IO_TIMEOUT))?;
                s.set_write_timeout(Some(IO_TIMEOUT))?;
                return Ok(s);
            }
            Err(e) => last = Some(e),
        }
    }
    Err(anyhow!("connexion impossible à {host}:{port} : {}", last.map(|e| e.to_string()).unwrap_or_default()))
}

pub fn tls_connector(conf: &ServerConf) -> Result<TlsConnector> {
    Ok(TlsConnector::builder()
        .danger_accept_invalid_certs(conf.allow_invalid_certs)
        .danger_accept_invalid_hostnames(conf.allow_invalid_certs)
        .build()?)
}

pub fn tls_wrap<S: Read + Write + std::fmt::Debug + 'static>(conf: &ServerConf, stream: S) -> Result<TlsStream<S>> {
    tls_connector(conf)?
        .connect(&conf.host, stream)
        .map_err(|e| {
            let detail = e.to_string();
            anyhow!("échec TLS avec {} : {detail}", conf.host)
        })
}
