#![windows_subsystem="windows"]
#[path="../release.rs"] mod release;
use release::{Result,version};
use std::{ffi::OsStr,fs::{self,OpenOptions},io::Write,os::windows::{ffi::OsStrExt,fs::MetadataExt,process::CommandExt},path::{Path,PathBuf},process::{Child,Command},ptr::{null,null_mut},thread,time::Duration};
use windows_sys::Win32::{Foundation::*,Security::{GetTokenInformation,TokenElevation,TOKEN_ELEVATION,TOKEN_QUERY},System::Threading::*,UI::WindowsAndMessaging::*};
const NO_WINDOW:u32=0x08000000;
fn wide(s:&OsStr)->Vec<u16>{s.encode_wide().chain([0]).collect()}
fn w(s:&str)->Vec<u16>{s.encode_utf16().chain([0]).collect()}
fn elevated()->Result<bool>{unsafe{
 let mut h=null_mut(); if OpenProcessToken(GetCurrentProcess(),TOKEN_QUERY,&mut h)==0{return Err("token".into())}
 let h=Owned(h);let mut e:TOKEN_ELEVATION=std::mem::zeroed();let mut n=0;
 if GetTokenInformation(h.0,TokenElevation,&mut e as *mut _ as _,std::mem::size_of_val(&e) as u32,&mut n)==0{return Err("token".into())}Ok(e.TokenIsElevated!=0)
}}
struct Owned(HANDLE); impl Drop for Owned{fn drop(&mut self){unsafe{CloseHandle(self.0);}}}
struct Stage(PathBuf);impl Drop for Stage{fn drop(&mut self){let _=fs::remove_file(&self.0);}}
fn id()->Result<String>{use ring::rand::{SecureRandom,SystemRandom};let mut a=[0u8;16];SystemRandom::new().fill(&mut a).map_err(|_|"random".to_string())?;Ok(a.iter().map(|b|format!("{b:02x}")).collect())}
fn exe_version(p:&Path)->Result<String>{let o=Command::new(p).arg("--update-version").creation_flags(NO_WINDOW).output().map_err(|_|"version query".to_string())?;if !o.status.success()||o.stdout.len()>64{return Err("version query failed".into())}let v=std::str::from_utf8(&o.stdout).map_err(|_|"version query")?.trim();version(v)?;Ok(v.into())}
fn launch(p:&Path,hidden:bool)->Result<Child>{let mut c=Command::new(p);if hidden{c.arg("--background");}c.current_dir(p.parent().ok_or("app path")?).creation_flags(NO_WINDOW).spawn().map_err(|_|"restart failed".into())}
fn replace(target:&Path,from:&Path,backup:Option<&Path>)->Result<()>{
 use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;
 let t=wide(target.as_os_str());let f=wide(from.as_os_str());let b=backup.map(|p|wide(p.as_os_str()));
 if unsafe{ReplaceFileW(t.as_ptr(),f.as_ptr(),b.as_ref().map_or(null(),|x|x.as_ptr()),0,null(),null())}==0 {return Err(format!("atomic replacement failed: {}",std::io::Error::last_os_error()))}Ok(())
}
fn apply(pid:u32)->Result<()>{
 if elevated()? {return Err("updates run without elevation only".into())}
 let mutex=unsafe{CreateMutexW(null(),0,w(r"Local\PocketPCRemote.ReleaseApply.v1").as_ptr())};
 if mutex.is_null(){return Err("update mutex".into())}let already=unsafe{GetLastError()}==ERROR_ALREADY_EXISTS;let _mutex=Owned(mutex);if already{return Ok(())}
 let d=release::app_dir()?;let target=d.join("PocketPCRemote.exe");
 let mt=fs::symlink_metadata(&target).map_err(|_|"missing application")?;
 if !mt.is_file()||mt.file_attributes()&0x400!=0{return Err("application path is not a regular file".into())}
 // Only stop the exact installed process and its own UI, never another program.
 let proc=unsafe{OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION|0x00100000,0,pid)};if proc.is_null(){return Err("application already exited".into())}
 let proc=Owned(proc);let mut buf=vec![0u16;32768];let mut len=buf.len() as u32;
 if unsafe{QueryFullProcessImageNameW(proc.0,0,buf.as_mut_ptr(),&mut len)}==0{return Err("application path unavailable".into())}
 let existing=PathBuf::from(String::from_utf16(&buf[..len as usize]).map_err(|_|"application path")?);
 if fs::canonicalize(existing).map_err(|_|"app path")?!=fs::canonicalize(&target).map_err(|_|"target path")? {return Err("unrelated process".into())}
 let root=release::Source::from_install(&d)?;let m=root.manifest()?;let current=exe_version(&target)?;
 if version(&current)? >= version(&m.version)?{return Ok(())}
 let rejected=d.join(format!("update-rejected-{}.txt",m.windows.sha256));if rejected.exists(){return Err("release previously failed".into())}
 let bytes=root.asset(&m.windows,false)?;
 let nonce=id()?;let stage=Stage(d.join(format!("PocketPCRemote.staged-{nonce}.exe")));
 {let mut f=OpenOptions::new().write(true).create_new(true).open(&stage.0).map_err(|_|"cannot stage release in chosen folder")?;f.write_all(&bytes).and_then(|_|f.sync_all()).map_err(|_|"cannot stage executable")?;}
 drop(bytes);
 let candidate=release::read(&stage.0,m.windows.size)?;
 if candidate.len() as u64!=m.windows.size||release::hash(&candidate)!=m.windows.sha256||exe_version(&stage.0)?!=m.version{return Err("staged release does not match signed version".into())}
 drop(candidate);
 let hwnd=unsafe{FindWindowW(w("PocketPCRemote.Pair.v1").as_ptr(),null())};let mut owner=0;
 if hwnd.is_null() || unsafe{GetWindowThreadProcessId(hwnd,&mut owner)}==0||owner!=pid{return Err("no matching window".into())}
 let hidden=unsafe{IsWindowVisible(hwnd)}==0;
 // Same graceful path as tray > Exit. Never force-terminate a process.
 if unsafe{PostMessageW(hwnd,WM_SYSCOMMAND,0x1340,0)}==0{return Err("cannot request graceful restart".into())}
 if unsafe{WaitForSingleObject(proc.0,30000)}!=WAIT_OBJECT_0{return Err("restart deferred (app is busy)".into())}
 let backup=d.join(format!("PocketPCRemote.previous-{current}-{nonce}.exe"));
 if let Err(e)=replace(&target,&stage.0,Some(&backup)){let _=launch(&target,hidden);return Err(e)}
 let started=match launch(&target,hidden){Ok(mut child)=>{thread::sleep(Duration::from_secs(4));matches!(child.try_wait(),Ok(None))},Err(_)=>false};
 if started{return Ok(())}
 // Failed start: block this digest from recurring and restore the previous intact binary.
 if let Ok(mut f)=OpenOptions::new().write(true).create_new(true).open(&rejected){let _=f.write_all(b"Startup failed; publish a corrected higher version.");}
 replace(&target,&backup,None)?;let _=launch(&target,hidden);Err("new build failed to stay open; previous restored".into())
}
fn main(){
 let args:Vec<_>=std::env::args().skip(1).collect();let r=match args.as_slice(){
 [op,pid] if op=="--apply"=>pid.parse::<u32>().map_err(|_|"invalid pid".to_string()).and_then(apply),
 [op] if op=="--verify-feed"=>(||{let d=release::app_dir()?;let root=release::Source::from_install(&d)?;let m=root.manifest()?;for (a,mobile) in [(&m.windows,false),(&m.android,true)]{let _=root.asset(a,mobile)?;}println!("verified {}",m.version);Ok(())})(),
 _=>Err("Usage: --verify-feed or internal --apply".into())};
 if let Err(e)=r{eprintln!("{e}");std::process::exit(1)}
}

#[cfg(test)]
mod transaction_tests {
 use super::*;
 #[test]fn atomic_replace_then_restore_keeps_both_versions(){
   let d=std::env::temp_dir().join(format!("pc-buddy-swap-{}",id().unwrap()));fs::create_dir(&d).unwrap();
   let old=d.join("installed.bin");let incoming=d.join("incoming.bin");let prev=d.join("backup.bin");
   fs::write(&old,b"old").unwrap();fs::write(&incoming,b"new").unwrap();
   replace(&old,&incoming,Some(&prev)).unwrap();assert_eq!(fs::read(&old).unwrap(),b"new");assert_eq!(fs::read(&prev).unwrap(),b"old");
   replace(&old,&prev,None).unwrap();assert_eq!(fs::read(&old).unwrap(),b"old");
   fs::remove_file(old).unwrap();fs::remove_dir(d).unwrap();
 }
}
