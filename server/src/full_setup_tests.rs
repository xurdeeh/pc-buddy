use super::*;
use ring::{
    rand::SystemRandom,
    signature::{self, KeyPair},
};
use serde_json::{json, Value};

fn manifest() -> Manifest {
    serde_json::from_value(
        json!({"schema":1,"product":"pocket-pc-remote","version":"2.0.0","version_code":7,
        "windows":{"size":2,"sha256":hash(b"pc")},"android":{"size":3,"sha256":hash(b"apk")}}),
    )
    .unwrap()
}
fn inventory() -> Value {
    json!({"schema":1,"product":"pc-buddy-distribution","version":"2.0.0","minimum_helper":"1.0.0","windows_update":"full-installer","files":[
        {"role":"windows","size":2,"sha256":hash(b"pc")},{"role":"android","size":3,"sha256":hash(b"apk")},
        {"role":"setup","size":5,"sha256":hash(b"setup")}]})
}
#[test]
fn signed_setup_offer_accepts_both_known_policies_and_authenticates_all_roles() {
    let rng = SystemRandom::new();
    let alg = &signature::ECDSA_P256_SHA256_FIXED_SIGNING;
    let der = signature::EcdsaKeyPair::generate_pkcs8(alg, &rng).unwrap();
    let key = signature::EcdsaKeyPair::from_pkcs8(alg, der.as_ref(), &rng).unwrap();
    let m = manifest();
    let seal = |v: &Value| {
        let p = serde_json::to_vec(v).unwrap();
        let sig = key.sign(&rng, &p).unwrap();
        json!({"payload":STANDARD.encode(p),"signature":STANDARD.encode(sig.as_ref())})
    };
    let verify = |env: &Value| {
        verified_offer(
            &serde_json::to_vec(env).unwrap(),
            key.public_key().as_ref(),
            &m,
        )
    };
    let mut v = inventory();
    let b = verify(&seal(&v)).unwrap();
    assert_eq!((b.sha256, b.size), (hash(b"setup"), 5));
    v["windows_update"] = "main-only".into();
    assert!(verify(&seal(&v)).is_ok());
    let mut broken = seal(&v);
    broken["payload"] = STANDARD.encode(b"{}").into();
    assert!(verify(&broken).is_err());
    for path in [
        "/files/0/sha256",
        "/files/1/sha256",
        "/files/2/sha256",
        "/files/0/size",
        "/files/1/size",
        "/files/2/size",
        "/version",
        "/minimum_helper",
        "/windows_update",
        "/product",
        "/schema",
    ] {
        let mut bad = inventory();
        let value = if path.ends_with("sha256") {
            if path == "/files/2/sha256" {
                "not-a-hash".into()
            } else {
                hash(b"other").into()
            }
        } else if path.ends_with("size") {
            0.into()
        } else if path == "/schema" {
            2.into()
        } else {
            "invalid".into()
        };
        *bad.pointer_mut(path).unwrap() = value;
        assert!(verify(&seal(&bad)).is_err(), "{path}");
    }
    for i in 0..3 {
        let mut bad = inventory();
        let dupe = bad["files"][i].clone();
        bad["files"].as_array_mut().unwrap().push(dupe);
        assert!(verify(&seal(&bad)).is_err(), "duplicate role {i}");
        let mut bad = inventory();
        bad["files"].as_array_mut().unwrap().remove(i);
        assert!(verify(&seal(&bad)).is_err(), "missing role {i}");
    }
    let mut bad = inventory();
    bad["files"][2]["size"] = (MAX + 1).into();
    assert!(verify(&seal(&bad)).is_err());
}
#[test]
fn setup_only_comes_from_official_compiled_online_channel() {
    for (url, built, ok) in [
        (OFFICIAL_BASE, Some(OFFICIAL_BASE), true),
        (OFFICIAL_BASE, None, false),
        (OFFICIAL_BASE, Some("disabled"), false),
        (
            "https://github.com/x/fork/releases/latest/download/",
            Some(OFFICIAL_BASE),
            false,
        ),
        (
            "https://github.com/x/fork/releases/latest/download/",
            Some("https://github.com/x/fork/releases/latest/download/"),
            false,
        ),
    ] {
        let src = Source::Online(https_feed::Channel::parse(url).unwrap());
        assert_eq!(trusted_channel(&src, built).is_ok(), ok);
    }
    assert!(trusted_channel(&Source::Offline(PathBuf::new()), Some(OFFICIAL_BASE)).is_err());
    assert_eq!(setup_name("1.2.9").unwrap(), "PC-Buddy-Setup-1.2.9-x64.exe");
    for x in ["../../bad", "1.02.3", "999999.0.0"] {
        assert!(setup_name(x).is_err());
    }
}
#[test]
fn public_repair_requires_exact_signed_installed_release_and_bytes() {
    let m = manifest();
    assert!(check_repair_identity(&m, "2.0.0", b"pc").is_ok());
    for (v, bytes) in [
        ("1.9.9", &b"pc"[..]),
        ("2.0.1", b"pc"),
        ("2.0.0", b"PC"),
        ("2.0.0", b"p"),
    ] {
        assert!(check_repair_identity(&m, v, bytes).is_err());
    }
    assert!(repair_result(Some(0)).is_ok());
    assert_eq!(repair_result(Some(6)).unwrap_err(), "repair_cancelled");
    assert!(repair_result(Some(13)).is_err());
    assert!(repair_result(None).is_err());
}

#[test]
fn verified_stage_calls_a_fake_once_with_pins_and_preserves_unrelated_files() {
    let root = known_local_data().unwrap().join(format!(
        "PCBuddy-setup-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let dir = self.0.join(CACHE);
            if let Ok(files) = fs::read_dir(&dir) {
                for f in files {
                    fs::remove_file(f.unwrap().path()).unwrap();
                }
                fs::remove_dir(&dir).unwrap();
            }
            fs::remove_dir(&self.0).unwrap();
        }
    }
    let _scratch = Scratch(root.clone());
    let data = fs::read(std::env::current_exe().unwrap()).unwrap();
    let b = Blob {
        sha256: hash(&data),
        size: data.len() as u64,
    };
    let v = env!("CARGO_PKG_VERSION");
    let mut calls = 0;
    for _ in 0..2 {
        stage_and_launch(&root, v, &b, &data, |p| {
            assert_eq!(exe_version(p).unwrap(), v);
            assert!(
                OpenOptions::new().write(true).open(p).is_err(),
                "pinned during fake spawn"
            );
            calls += 1;
            Ok(())
        })
        .unwrap();
    }
    assert_eq!(calls, 2);
    let fail = |_: &Path| -> Result<()> { panic!("must not launch") };
    let nope = Blob {
        sha256: hash(b"x"),
        size: b.size,
    };
    assert!(stage_and_launch(&root, v, &nope, &data, fail).is_err());
    assert!(stage_and_launch(&root, v, &b, &data[1..], fail).is_err());
    assert!(stage_and_launch(&root, "98.1.1", &b, &data, fail).is_err());
    assert!(
        matches!(stage_and_launch(&root,v,&b,&data,|_|Err("fake launch failed".into())),Err(e) if e=="fake launch failed")
    );
    let staged = root.join(CACHE).join(cache_name(v, &b.sha256));
    assert!(!staged.exists(), "own file cleaned on failed fake launch");
    fs::write(&staged, b"other contents").unwrap();
    assert!(
        stage_and_launch(&root, v, &b, &data, fail).is_err(),
        "reused cache must be checked on disk"
    );
    assert_eq!(fs::read(&staged).unwrap(), b"other contents");
    fs::remove_file(staged).unwrap();
    let altered = root.join(CACHE).join("unrelated.txt");
    fs::write(&altered, b"untouched").unwrap();
    assert!(stage_and_launch(&root, v, &b, &data, fail).is_err());
    assert_eq!(fs::read(altered).unwrap(), b"untouched");
}

#[test]
fn setup_reports_started_only_after_a_live_child_survives_startup_grace() {
    let mut polls = 0;
    let mut waits = 0;
    assert!(check_startup(
        || {
            polls += 1;
            Ok(true)
        },
        || {
            waits += 1;
        }
    )
    .is_ok());
    assert_eq!((polls, waits), (2, 1));
    let mut polls = 0;
    assert!(check_startup(
        || {
            polls += 1;
            Ok(polls == 1)
        },
        || {}
    )
    .is_err());
    assert!(check_startup(|| Ok(false), || panic!("known exit should not wait")).is_err());
    assert!(check_startup(
        || Err("query failed".into()),
        || panic!("unknown child should not wait")
    )
    .is_err());
    assert!(fixed_local(&known_local_data().unwrap()).is_ok());
    assert!(fixed_local(Path::new(r"\\server\share")).is_err());
    assert!(std::env::split_paths(&system_search_path().unwrap())
        .all(|p| p.is_absolute() && p.is_dir()));
}

#[test]
#[ignore = "downloads the current public signed setup for read-only staging; never executes it"]
fn live_public_setup_is_verified_and_pinned_without_execution() {
    let source = Source::Online(https_feed::Channel::parse(OFFICIAL_BASE).unwrap());
    let m = source.manifest().unwrap();
    let b = source.setup_offer(&m).unwrap();
    let channel = trusted_channel(&source, option_env!("PCBUDDY_UPDATE_BASE")).unwrap();
    let data = channel
        .get(&setup_name(&m.version).unwrap(), b.size)
        .unwrap();
    assert_eq!(data.len() as u64, b.size);
    assert_eq!(hash(&data), b.sha256);
    let root = known_local_data().unwrap().join(format!(
        "PCBuddy-live-setup-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let cache = self.0.join(CACHE);
            if let Ok(files) = fs::read_dir(&cache) {
                for file in files {
                    fs::remove_file(file.unwrap().path()).unwrap();
                }
                fs::remove_dir(&cache).unwrap();
            }
            fs::remove_dir(&self.0).unwrap();
        }
    }
    let _scratch = Scratch(root.clone());
    let mut verified = 0;
    stage_and_launch(&root, &m.version, &b, &data, |p| {
        assert_eq!(exe_version(p).unwrap(), m.version);
        assert!(OpenOptions::new().write(true).open(p).is_err());
        verified += 1;
        Ok(()) // fake launcher: never start the installer or change settings
    })
    .unwrap();
    assert_eq!(verified, 1);
    println!(
        "Verified public setup {} ({} bytes), fake launch only",
        m.version, b.size
    );
}
