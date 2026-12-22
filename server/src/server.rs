use crate::{api::Api, identity::Identity, lan::Lan};
use hyper::{server::conn::http1, service::service_fn};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::{
    net::{IpAddr, TcpListener},
    sync::Arc,
    time::Duration,
};
use tokio::sync::Semaphore;
use tokio_rustls::{
    rustls::{
        self,
        pki_types::{CertificateDer, PrivatePkcs8KeyDer},
    },
    TlsAcceptor,
};

pub const PORT: u16 = 47823;
#[derive(Clone, Copy)]
pub enum Origin {
    Home(Lan),
    TestLoop,
}
impl Origin {
    fn allows(self, ip: IpAddr) -> bool {
        match self {
            Self::Home(l) => l.contains(ip),
            Self::TestLoop => ip.is_loopback(),
        }
    }
}

pub fn tls(id: &Identity) -> Result<TlsAcceptor, String> {
    let mut conf = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])
    .map_err(|_| "Не удалось настроить TLS 1.3.")?
    .with_no_client_auth()
    .with_single_cert(
        vec![CertificateDer::from(id.cert.clone())],
        PrivatePkcs8KeyDer::from(id.key.clone()).into(),
    )
    .map_err(|_| "Ошибка локального сертификата.")?;
    conf.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(conf)))
}

pub async fn serve(
    listener: TcpListener,
    origin: Origin,
    acceptor: TlsAcceptor,
    api: Arc<Api>,
    mut done: tokio::sync::oneshot::Receiver<()>,
) -> Result<(), String> {
    listener
        .set_nonblocking(true)
        .map_err(|_| "Не удалось подготовить сетевой порт.")?;
    let listener = tokio::net::TcpListener::from_std(listener)
        .map_err(|_| "Не удалось открыть слушающий сокет.")?;
    let limit = Arc::new(Semaphore::new(12));
    loop {
        tokio::select! {
         _=&mut done=>break,
         incoming=listener.accept()=>{
          let (tcp,remote)=match incoming{Ok(x)=>x,Err(_)=>return Err("Ошибка сетевого интерфейса.".into())};
          if !origin.allows(remote.ip())||!api.admit(remote.ip()){continue}
          let Ok(permit)=limit.clone().try_acquire_owned()else{continue};
          let tls=acceptor.clone();let state=api.clone();
          tokio::spawn(async move{let _limit=permit;
           let Ok(Ok(stream))=tokio::time::timeout(Duration::from_secs(5),tls.accept(tcp)).await else{return};
           let io=TokioIo::new(stream);let service=service_fn(move|r|crate::api::handle(state.clone(),remote.ip(),r));
           let mut b=http1::Builder::new();b.keep_alive(false).max_headers(24).max_buf_size(16384).timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(4));
           let _=tokio::time::timeout(Duration::from_secs(12),b.serve_connection(io,service)).await;
          });
         }
        }
    }
    Ok(())
}

pub fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(8)
        .enable_all()
        .build()
        .map_err(|_| "Не удалось запустить сетевой поток.".into())
}
