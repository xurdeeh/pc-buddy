//! End-to-end test: fresh keys in RAM, loopback only, no real control actions.
use crate::{api, identity, server};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::{client::conn::http1, Method, Request};
use hyper_util::rt::TokioIo;
use serde_json::{json, Value};
use std::{
    net::{Ipv4Addr, SocketAddr, TcpListener},
    sync::Arc,
    time::Duration,
};
use tokio_rustls::{
    rustls::{
        self,
        pki_types::{CertificateDer, ServerName},
    },
    TlsConnector,
};

async fn send(
    addr: SocketAddr,
    cert: &[u8],
    host: Ipv4Addr,
    token: &str,
    path: &str,
    body: Option<Value>,
) -> Result<(u16, Value), String> {
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(CertificateDer::from(cert.to_vec()))
        .map_err(|_| "test certificate")?;
    let c = rustls::ClientConfig::builder_with_provider(server::tls_provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| "test TLS configuration")?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let tcp = tokio::net::TcpStream::connect(addr)
        .await
        .map_err(|_| "test socket")?;
    let socket = TlsConnector::from(Arc::new(c))
        .connect(ServerName::IpAddress(host.into()), tcp)
        .await
        .map_err(|_| "test TLS verification")?;
    let (mut client, conn) = http1::handshake(TokioIo::new(socket))
        .await
        .map_err(|_| "test HTTP")?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let method = if body.is_some() {
        Method::POST
    } else {
        Method::GET
    };
    let mut b = Request::builder()
        .method(method)
        .uri(path)
        .header("host", addr.to_string())
        .header("connection", "close");
    if !token.is_empty() {
        b = b.header("authorization", format!("Bearer {token}"))
    }
    if body.is_some() {
        b = b.header("content-type", "application/json")
    }
    let r = b
        .body(Full::new(Bytes::from(
            body.map(|v| v.to_string()).unwrap_or_default(),
        )))
        .map_err(|_| "test request")?;
    let res = tokio::time::timeout(Duration::from_secs(8), client.send_request(r))
        .await
        .map_err(|_| "HTTP timeout")?
        .map_err(|_| "HTTP test request failed")?;
    let status = res.status().as_u16();
    let data = res
        .into_body()
        .collect()
        .await
        .map_err(|_| "test response")?
        .to_bytes();
    Ok((
        status,
        serde_json::from_slice(&data).map_err(|_| "test JSON")?,
    ))
}
#[cfg(test)]
mod split_tls_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn small_unauthorized_post_sent_in_separate_tls_records_returns_401() {
        let _isolated = api::CONTROL_TEST.lock().unwrap();
        let rt = server::runtime().unwrap();
        rt.block_on(async{
            let host=Ipv4Addr::LOCALHOST;
            let id=identity::fresh(host).unwrap();
            let sock=TcpListener::bind((host,0)).unwrap();
            let addr=sock.local_addr().unwrap();
            let (stop,rx)=tokio::sync::oneshot::channel();
            let task=tokio::spawn(server::serve(sock,server::Origin::TestLoop,server::tls(&id).unwrap(),api::Api::new(&id.token,api::Mode::DryRun),rx));
            let mut roots=rustls::RootCertStore::empty();
            roots.add(CertificateDer::from(id.cert.clone())).unwrap();
            let c=rustls::ClientConfig::builder_with_provider(server::tls_provider())
                .with_protocol_versions(&[&rustls::version::TLS13]).unwrap()
                .with_root_certificates(roots).with_no_client_auth();
            let tls=TlsConnector::from(Arc::new(c));
            let tcp=tokio::net::TcpStream::connect(addr).await.unwrap();
            let mut s=tls.connect(ServerName::IpAddress(host.into()),tcp).await.unwrap();
            s.write_all(b"POST /api/display/off HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n").await.unwrap();
            s.flush().await.unwrap();
            let mut first=[0u8;1];
            // A 401 followed by early close with pending request bytes can be
            // converted into a connection reset by the Windows TCP stack.
            assert!(tokio::time::timeout(Duration::from_millis(70),s.read(&mut first)).await.is_err(),"response sent before small request body");
            s.write_all(b"{}").await.unwrap();s.flush().await.unwrap();
            let mut output=Vec::new();
            tokio::time::timeout(Duration::from_secs(2),s.read_to_end(&mut output)).await.unwrap().unwrap();
            let response=String::from_utf8(output).unwrap();
            assert!(response.starts_with("HTTP/1.1 401"),"{response}");
            assert!(response.contains("\"error\":\"unauthorized\""));
            // Known short but stalled bodies may not hold a connection until
            // the normal request timeout. Large/chunked/Expect requests get
            // immediate rejection without asking for or buffering their body.
            for framing in [
                "Content-Length: 2\r\n",
                "Content-Length: 4096\r\n",
                "Transfer-Encoding: chunked\r\n",
                "Content-Length: 2\r\nExpect: 100-continue\r\n",
            ] {
                let tcp=tokio::net::TcpStream::connect(addr).await.unwrap();
                let mut s=tls.connect(ServerName::IpAddress(host.into()),tcp).await.unwrap();
                let header=format!("POST /api/launch HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Type: application/json\r\nAuthorization: Bearer invalid\r\n{framing}\r\n");
                s.write_all(header.as_bytes()).await.unwrap();s.flush().await.unwrap();
                let mut output=Vec::new();
                tokio::time::timeout(Duration::from_secs(1),s.read_to_end(&mut output)).await.unwrap().unwrap();
                assert!(String::from_utf8_lossy(&output).starts_with("HTTP/1.1 401"),"{framing}: {output:?}");
            }
            // Rejected requests did not consume the fixture's launch cooldown.
            let (code,_)=send(addr,&id.cert,host,&id.token,"/api/launch",Some(json!({"id":"11111111111111111111111111111111"}))).await.unwrap();
            assert_eq!(code,200);
            let _=stop.send(());task.await.unwrap().unwrap();
        });
    }
}
fn check(b: bool, n: &str) -> Result<(), String> {
    if b {
        Ok(())
    } else {
        Err(format!("Проверка не прошла: {n}"))
    }
}
pub fn run() -> Result<String, String> {
    crate::pair_ui::self_test()?;
    let rt = server::runtime()?;
    rt.block_on(async{
  let host=Ipv4Addr::LOCALHOST;let id=identity::fresh(host)?;let other=identity::fresh(host)?;let sock=TcpListener::bind((host,0)).map_err(|_|"test bind")?;let addr=sock.local_addr().map_err(|_|"test address")?;
  let (stop,rx)=tokio::sync::oneshot::channel();let task=tokio::spawn(server::serve(sock,server::Origin::TestLoop,server::tls(&id)?,api::Api::new(&id.token,api::Mode::DryRun),rx));
  check(send(addr,&other.cert,host,&id.token,"/api/status",None).await.is_err(),"unknown TLS certificate")?;
  check(send(addr,&id.cert,Ipv4Addr::new(127,0,0,2),&id.token,"/api/status",None).await.is_err(),"wrong SAN")?;
  let req=|p:&'static str,body|send(addr,&id.cert,host,&id.token,p,body);
  check(send(addr,&id.cert,host,"","/api/status",None).await?.0==401,"missing token")?;
  check(send(addr,&id.cert,host,"deliberately-not-a-token","/api/status",None).await?.0==401,"invalid token")?;
  let (s,v)=req("/api/status",None).await?;check(s==200&&v["pc_name"]=="PC Buddy QA"&&v["ram_total_bytes"].as_u64().unwrap_or(0)>0&&v["ram_used_bytes"].as_u64().unwrap_or(0)>0&&v["apps"].as_array().is_some_and(|x|x.len()==3)&&v["capabilities"]["display_off"]==true&&v["capabilities"]["quick_launch"]==true&&v["network"]==json!({"kind":"ethernet","download_bps":125000000,"upload_bps":8400000}),"fixture status")?;
  tokio::time::sleep(Duration::from_millis(2200)).await;let (s,v)=req("/api/status",None).await?;check(s==200&&v["cpu_percent"].as_f64().is_some_and(|p|(0.0..=100.0).contains(&p)),"cached fixture utilization")?;
  check(req("/api/unknown",None).await?.0==404,"unknown route")?;
  check(send(addr,&id.cert,host,"","/api/media/artwork",None).await?.0==401,"private artwork")?;
  let (s,art)=req("/api/media/artwork",None).await?;
  check(s==200 && art["artwork_id"]==v["now_playing"]["artwork_id"] && art["artwork_base64"].is_string() && v["now_playing"].get("artwork_base64").is_none(),"artwork matches metadata")?;
  check(req("/api/media/artwork?url=x",None).await?.0==404,"fixed artwork route")?;
  check(req("/api/volume",Some(json!({"percent":101}))).await?.0==400,"volume range")?;
  check(req("/api/volume",Some(json!({"percent":23,"muted":true}))).await?.0==400,"ambiguous volume")?;
  check(req("/api/volume",Some(json!({"percent":23}))).await?.0==200,"dry volume")?;
  check(req("/api/volume",Some(json!({"muted":true}))).await?.0==200,"dry mute")?;
  check(req("/api/launch",Some(json!({"id":"not-allowed"}))).await?.0==400,"application allowlist")?;
  check(req("/api/launch",Some(json!({"id":"calculator"}))).await?.0==410,"retired legacy action")?;
  let fixture="11111111111111111111111111111111";
  check(req("/api/display/off",Some(json!({"monitor":1}))).await?.0==400,"display no arbitrary monitor")?;
  check(req("/api/display/off",Some(json!([]))).await?.0==400,"display object only")?;
  check(req("/api/display/off",Some(json!({}))).await?.0==200,"dry display")?;
  check(req("/api/launch",Some(json!({"id":fixture,"args":["x"]}))).await?.0==400,"no app arguments")?;
  check(req("/api/launch",Some(json!({"path":"x.exe"}))).await?.0==400,"no app paths")?;
  check(req("/api/launch",Some(json!({"id":"99999999999999999999999999999999"}))).await?.0==404,"unknown app")?;
  check(req("/api/launch",Some(json!({"id":fixture}))).await?.0==200,"dry launch")?;
  check(req("/api/launch",Some(json!({"id":fixture}))).await?.0==429,"launch cooldown")?;
  for action in ["lock","shutdown","sleep","restart"]{let (s,v)=req("/api/action/prepare",Some(json!({"action":action}))).await?;check(s==200,"prepare")?;
   let c=v["challenge"].as_str().ok_or("missing challenge")?;check(c.len()==48&&v["expires_in"]==30,"challenge schema")?;
   let f=json!({"action":action,"challenge":c});
   check(req("/api/action/confirm",Some(f.clone())).await?.0==200,"dry confirmation")?;
   check(req("/api/action/confirm",Some(f)).await?.0==409,"single-use")?;
  }
  for key in ["previous","play_pause","next"] {check(req("/api/media",Some(json!({"action":key}))).await?.0==200,"dry media")?;}
  check(req("/api/media",Some(json!({"action":"other"}))).await?.0==400,"media allowlist")?;
  check(send(addr,&id.cert,host,"","/api/media",Some(json!({"action":"next"}))).await?.0==401,"media auth")?;
  let plan=json!({"action":"sleep","delay_seconds":60});
  let (s,v)=req("/api/action/prepare",Some(plan.clone())).await?;check(s==200,"timer prepare")?;
  let c=v["challenge"].as_str().ok_or("missing timer challenge")?;
  check(req("/api/action/confirm",Some(json!({"action":"sleep","delay_seconds":120,"challenge":c}))).await?.0==409,"delay mismatch")?;
  let (_,v)=req("/api/action/prepare",Some(plan.clone())).await?;
  let confirm=json!({"action":"sleep","delay_seconds":60,"challenge":v["challenge"]});
  check(req("/api/action/confirm",Some(confirm)).await?.0==200,"timer scheduled")?;
  let (_,v)=req("/api/status",None).await?;
  check(v["power_timer"]["action"]=="sleep" && v["power_timer"]["remaining_seconds"].as_u64().is_some_and(|s|(1..=60).contains(&s)),"active timer")?;
  let (_,v)=req("/api/action/prepare",Some(plan)).await?;
  check(req("/api/action/confirm",Some(json!({"action":"sleep","delay_seconds":60,"challenge":v["challenge"]}))).await?.0==409,"timer not replaced")?;
  check(req("/api/timer/cancel",Some(json!({}))).await?.0==200,"timer cancelled")?;
  let (_,v)=req("/api/status",None).await?; check(v.get("power_timer").is_some_and(Value::is_null),"fresh cancellation")?;
  check(send(addr,&id.cert,host,"","/api/launch",Some(json!({"id":fixture}))).await?.0==401,"launch auth")?;
  check(send(addr,&id.cert,host,"","/api/display/off",Some(json!({}))).await?.0==401,"display auth")?;
  let _=stop.send(());task.await.map_err(|_|"test worker")??;
  let sock=TcpListener::bind((host,0)).map_err(|_|"test bind")?;let read_addr=sock.local_addr().map_err(|_|"test address")?;
  let (stop,rx)=tokio::sync::oneshot::channel();let task=tokio::spawn(server::serve(sock,server::Origin::TestLoop,server::tls(&id)?,api::Api::new(&id.token,api::Mode::ReadOnlyMetrics),rx));
  check(send(read_addr,&id.cert,host,&id.token,"/api/media/artwork",None).await?.0==403,"metrics mode has no artwork")?;
  for (p,body) in [("/api/display/off",json!({})),("/api/launch",json!({"id":fixture})),("/api/media",json!({"action":"next"})),("/api/action/prepare",json!({"action":"sleep"})),("/api/action/confirm",json!({"action":"restart","challenge":"x"})),("/api/timer/cancel",json!({}))]{
      check(send(read_addr,&id.cert,host,&id.token,p,Some(body)).await?.0==403,"read-only cannot control")?;
  }
  let _=stop.send(());task.await.map_err(|_|"read-only test worker")??;
  Ok(format!("Pocket PC Remote {} — OK\r\nTLS 1.3, незнакомый сертификат и неверный SAN отклонены; токен обязателен. Проверены допустимые ID, формат JSON, пробное изменение звука, отказ для удалённых приложений, подтверждение действий и повторное использование подтверждения. Никакие действия не выполнены.\r\nТестовый снимок (не показания компьютера): {}\r\nПроверка нативного окна и тестового QR завершена.\r\n",env!("CARGO_PKG_VERSION"),v))
 })
}

include!("resource_benchmark.rs");
pub fn benchmark() -> Result<String, String> {
    resource_benchmark::measure(false)
}
pub fn benchmark_real_readonly() -> Result<String, String> {
    resource_benchmark::measure(true)
}
