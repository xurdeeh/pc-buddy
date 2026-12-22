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
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::{
            JobObjects::*,
            Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        },
    };
    struct Owned(HANDLE);
    impl Drop for Owned {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
    // Accounting-only nested job for THIS disposable benchmark, no limits, no kill flag.
    // Includes exited workers in CPU time. Never enumerates unrelated user processes.
    struct Tree(Owned);
    struct Total {
        cpu_ms: f64,
        ws_mib: f64,
        private_mib: f64,
        members: u32,
        read: u32,
    }
    impl Tree {
        fn attach() -> Option<Self> {
            unsafe {
                let h = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if h.is_null() {
                    return None;
                }
                let job = Owned(h);
                (AssignProcessToJobObject(job.0, GetCurrentProcess() as HANDLE) != 0)
                    .then_some(Self(job))
            }
        }
        fn total(&self) -> Option<Total> {
            unsafe {
                let mut a: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
                if QueryInformationJobObject(
                    self.0 .0,
                    JobObjectBasicAccountingInformation,
                    (&mut a as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION).cast(),
                    std::mem::size_of_val(&a) as u32,
                    std::ptr::null_mut(),
                ) == 0
                {
                    return None;
                }
                #[repr(C)]
                struct Members {
                    assigned: u32,
                    listed: u32,
                    pids: [usize; 64],
                }
                let mut m: Members = std::mem::zeroed();
                if QueryInformationJobObject(
                    self.0 .0,
                    JobObjectBasicProcessIdList,
                    (&mut m as *mut Members).cast(),
                    std::mem::size_of_val(&m) as u32,
                    std::ptr::null_mut(),
                ) == 0
                    || m.listed as usize > m.pids.len()
                {
                    return None;
                }
                let mut result = Total {
                    cpu_ms: (a.TotalUserTime + a.TotalKernelTime) as f64 / 10000.,
                    ws_mib: 0.,
                    private_mib: 0.,
                    members: m.assigned,
                    read: 0,
                };
                for &pid in &m.pids[..m.listed as usize] {
                    let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid as u32);
                    if handle.is_null() {
                        continue;
                    }
                    let h = Owned(handle);
                    let mut belongs = 0;
                    if IsProcessInJob(h.0, self.0 .0, &mut belongs) == 0 || belongs == 0 {
                        continue;
                    }
                    let mut mem = Counters::default();
                    mem.cb = std::mem::size_of::<Counters>() as u32;
                    if K32GetProcessMemoryInfo(h.0 as isize, &mut mem, mem.cb) != 0 {
                        result.read += 1;
                        result.private_mib += mem.private_bytes as f64 / 1048576.;
                        result.ws_mib += mem.ws as f64 / 1048576.;
                    }
                }
                Some(result)
            }
        }
    }
    fn describe(label: &str, start: Option<&Total>, end: Option<&Total>) -> String {
        match (start,end) {
            (Some(b),Some(a))=>format!("TREE {label} cpu_ms={:.1} ws_sum_mib={:.1} private_mib={:.1} sampled_members={}/{}{}",a.cpu_ms-b.cpu_ms,a.ws_mib,a.private_mib,a.read,a.members,if a.read==a.members{""}else{" PARTIAL"}),
            _=>format!("TREE {label} unavailable (job accounting); parent-only values above")
        }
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
    #[ignore = "local-only fixture measurement at phone cadence"]
    fn cpu_ram_loopback() {
        println!("{}", measure(false).unwrap());
    }
    pub(super) fn measure(real: bool) -> Result<String, String> {
        let tree = Tree::attach();
        let observe = || tree.as_ref().and_then(Tree::total);
        let rt = server::runtime()?;
        rt.block_on(async {
            let host = Ipv4Addr::LOCALHOST;
            let id = identity::fresh(host)?;
            let sock = TcpListener::bind((host,0)).map_err(|_| "bench socket")?;
            let addr = sock.local_addr().map_err(|_| "bench address")?;
            let (stop,rx) = tokio::sync::oneshot::channel();
            let mode = if real {api::Mode::ReadOnlyMetrics} else {api::Mode::DryRun};
            let service = server::serve(sock,server::Origin::TestLoop,server::tls(&id)?,api::Api::new(&id.token,mode),rx);
            let task = tokio::spawn(service);
            tokio::time::sleep(Duration::from_millis(100)).await;
            let b = snapshot()?;
            let bt = observe();
            tokio::time::sleep(Duration::from_secs(8)).await;
            let i = snapshot()?;
            let it = observe();

            let mut timings = Vec::new();
            for n in 0..6 {
                if n != 0 { tokio::time::sleep(Duration::from_millis(4100)).await; }
                let t = std::time::Instant::now();
                let (v,s) = send(addr,&id.cert,host,&id.token,"/api/status",None).await?;
                if v!=200 || s["ram_total_bytes"].as_u64().unwrap_or(0)==0 {
                    return Err("Benchmark status request failed".into());
                }
                timings.push((t.elapsed().as_millis(),s["gpu_source"].as_str().unwrap_or("none").to_string()));
            }
            let a = snapshot()?;
            let at = observe();
            let active=format!("BENCH version={} idle_8s_cpu_ms={:.1} idle_ws_mib={:.1} idle_private_mib={:.1} six_polls_cpu_ms={:.1} polled_ws_mib={:.1} polled_private_mib={:.1} https_roundtrip_ms={:?}",env!("CARGO_PKG_VERSION"),i.0-b.0,i.1,i.2,a.0-i.0,a.1,a.2,timings);

            tokio::time::sleep(Duration::from_secs(10)).await;
            let parked = snapshot()?;
            let pt = observe();
            let idle=format!("AFTER_10S no_requests CPU_ms={:.1} ws_mib={:.1} private_mib={:.1}",parked.0-a.0,parked.1,parked.2);
            let _ = stop.send(());
            task.await.map_err(|_|"bench worker")??;

            let mode=if real {"real_readonly_loopback"} else {"synthetic_fixture_loopback"};
            let tree_idle=describe("idle",bt.as_ref(),it.as_ref());
            let tree_active=describe("active",it.as_ref(),at.as_ref());
            let tree_parked=describe("parked",at.as_ref(),pt.as_ref());
            Ok(format!("{active}\r\n{idle}\r\nmode={mode}; first two lines: parent incl. test HTTPS client.\r\n{tree_idle}\r\n{tree_active}\r\n{tree_parked}\r\nCPU includes exited descendants; WS sum can double-count shared pages. A separately installed sensor service is NOT included."))
        })
    }
}
