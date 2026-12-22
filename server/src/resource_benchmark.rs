// Deliberately opt-in: compare identical local TLS request patterns with disposable credentials. No control actions.
mod resource_benchmark {
    use super::*;
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        cb: u32,
        faults: u32,
        peak_ws: usize,
        ws: usize,
        peak_paged: usize,
        paged: usize,
        peak_nonpaged: usize,
        nonpaged: usize,
        pagefile: usize,
        peak_pagefile: usize,
        private_bytes: usize,
    }
    #[repr(C)]
    #[derive(Default)]
    struct Ft {
        lo: u32,
        hi: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn GetProcessTimes(
            h: isize,
            create: *mut Ft,
            exit: *mut Ft,
            kernel: *mut Ft,
            user: *mut Ft,
        ) -> i32;
        fn K32GetProcessMemoryInfo(h: isize, c: *mut Counters, size: u32) -> i32;
    }
    fn snapshot() -> Result<(f64, f64, f64), String> {
        let (mut c, mut e, mut k, mut u) =
            (Ft::default(), Ft::default(), Ft::default(), Ft::default());
        let mut mem = Counters::default();
        mem.cb = std::mem::size_of::<Counters>() as u32;
        unsafe {
            let h = GetCurrentProcess();
            if GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u) == 0
                || K32GetProcessMemoryInfo(h, &mut mem, mem.cb) == 0
            {
                return Err("Process counters not available".into());
            }
        }
        let ticks = |t: Ft| ((t.hi as u64) << 32) | t.lo as u64;
        Ok((
            (ticks(k) + ticks(u)) as f64 / 10000.0,
            mem.ws as f64 / 1048576.0,
            mem.private_bytes as f64 / 1048576.0,
        ))
    }
    #[cfg(test)]
    #[test]
    #[ignore = "local-only measurement; six real read-only polls at phone cadence"]
    fn cpu_ram_loopback() {
        println!("{}", measure().unwrap());
    }
    pub(super) fn measure() -> Result<String, String> {
        let rt = server::runtime()?;
        rt.block_on(async{
let host=Ipv4Addr::LOCALHOST;let id=identity::fresh(host)?;let sock=TcpListener::bind((host,0)).map_err(|_|"bench socket")?;let addr=sock.local_addr().map_err(|_|"bench address")?;let (stop,rx)=tokio::sync::oneshot::channel();let task=tokio::spawn(server::serve(sock,server::Origin::TestLoop,server::tls(&id)?,api::Api::new(&id.token,api::Mode::DryRun),rx));
tokio::time::sleep(Duration::from_millis(100)).await;
let b=snapshot()?;tokio::time::sleep(Duration::from_secs(8)).await;let i=snapshot()?;
let mut l=Vec::new();for n in 0..6{if n!=0{tokio::time::sleep(Duration::from_millis(4100)).await}let t=std::time::Instant::now();
 let(v,s)=send(addr,&id.cert,host,&id.token,"/api/status",None).await?;if v!=200||s["ram_total_bytes"].as_u64().unwrap_or(0)==0{return Err("Benchmark status request failed".into())} l.push((t.elapsed().as_millis(),s["gpu_source"].as_str().unwrap_or("none").to_string()));}
let a=snapshot()?; let active=format!("BENCH version={} idle_8s_cpu_ms={:.1} idle_ws_mib={:.1} idle_private_mib={:.1} six_polls_cpu_ms={:.1} polled_ws_mib={:.1} polled_private_mib={:.1} https_roundtrip_ms={:?}",env!("CARGO_PKG_VERSION"),i.0-b.0,i.1,i.2,a.0-i.0,a.1,a.2,l);
tokio::time::sleep(Duration::from_secs(10)).await;let parked=snapshot()?;let idle=format!("AFTER_10S no_requests CPU_ms={:.1} ws_mib={:.1} private_mib={:.1}",parked.0-a.0,parked.1,parked.2);
let _=stop.send(());task.await.map_err(|_|"bench worker")??;
Ok(format!("{active}\r\n{idle}\r\nLocal test only; counters include this process and its HTTPS client, not child-process memory or CPU."))
})
    }
}
