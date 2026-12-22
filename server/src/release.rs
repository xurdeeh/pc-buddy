//! Signed, content-addressed release feed. No file names or URLs are accepted from clients.
use std::{fs::{self, File, OpenOptions},io::{self,Read},os::windows::fs::{MetadataExt,OpenOptionsExt},path::{Component,Path,PathBuf,Prefix},sync::Mutex};
use base64::{engine::general_purpose::STANDARD,Engine};
use ring::{digest,signature};
use serde::Deserialize;
pub const MAX:u64=64*1024*1024;
const REPARSE:u32=0x400;
const PIN:&str=include_str!("../release/public-key.hex");
pub type Result<T>=std::result::Result<T,String>;
#[derive(Clone,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Blob {pub sha256:String,pub size:u64}
#[derive(Clone,Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest{schema:u32,product:String,pub version:String,pub version_code:u32,pub windows:Blob,pub android:Blob}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope{payload:String,signature:String}
fn invalid()->String{"invalid or unavailable release".into()}
pub fn version(v:&str)->Result<[u32;3]>{
 let mut a=[0;3];let mut parts=v.split('.');
 for slot in &mut a {let s=parts.next().ok_or_else(invalid)?;if s.is_empty()||s.len()>9||(s.len()>1&&s.starts_with('0'))||!s.bytes().all(|c|c.is_ascii_digit()){return Err(invalid())}*slot=s.parse().map_err(|_|invalid())?;}
 if parts.next().is_some(){return Err(invalid())}Ok(a)
}
fn hex(s:&str)->Result<Vec<u8>>{
 if s.len()%2!=0||!s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)){return Err(invalid())}
 (0..s.len()).step_by(2).map(|i|u8::from_str_radix(&s[i..i+2],16).map_err(|_|invalid())).collect()
}
pub fn hash(b:&[u8])->String{digest::digest(&digest::SHA256,b).as_ref().iter().map(|b|format!("{b:02x}")).collect()}
pub fn checked_dir(p:&Path)->Result<()> {
 let mut c=p.components();if !matches!(c.next(),Some(Component::Prefix(x)) if matches!(x.kind(),Prefix::Disk(_)))||!matches!(c.next(),Some(Component::RootDir)){return Err(invalid())}
 for x in c{if !matches!(x,Component::Normal(s) if !s.to_string_lossy().contains(':')){return Err(invalid())}}
 for ancestor in p.ancestors(){let m=fs::symlink_metadata(ancestor).map_err(|_|invalid())?;if m.file_attributes()&REPARSE!=0||!m.is_dir(){return Err(invalid())}}
 Ok(())
}
fn open(p:&Path)->Result<File>{
 let f=OpenOptions::new().read(true).custom_flags(0x00200000).open(p).map_err(|_|invalid())?;
 let m=f.metadata().map_err(|_|invalid())?;
 if !m.is_file()||m.file_attributes()&REPARSE!=0{return Err(invalid())} Ok(f)
}
pub fn read(p:&Path,max:u64)->Result<Vec<u8>>{
 let f=open(p)?;let n=f.metadata().map_err(|_|invalid())?.len();if n==0||n>max{return Err(invalid())}
 let mut v=Vec::with_capacity(n as usize);f.take(max+1).read_to_end(&mut v).map_err(|_|invalid())?;if v.len() as u64!=n{return Err(invalid())}Ok(v)
}
pub fn feed_for(dir:&Path)->Result<PathBuf>{
 let c=dir.join("release-feed.txt");
 let root=match fs::symlink_metadata(&c){Ok(_)=>{let b=read(&c,2048)?;let s=std::str::from_utf8(&b).map_err(|_|invalid())?.trim().trim_start_matches('\u{feff}');PathBuf::from(s)},Err(e) if e.kind()==io::ErrorKind::NotFound=>return Err("no_release".into()),Err(_)=>return Err(invalid())};
 if fs::symlink_metadata(&root).is_err_and(|e|e.kind()==io::ErrorKind::NotFound){return Err("no_release".into())} checked_dir(&root)?;Ok(root)
}
pub fn app_dir()->Result<PathBuf>{let exe=std::env::current_exe().map_err(|_|invalid())?;let d=exe.parent().ok_or_else(invalid)?.to_owned();checked_dir(&d)?;Ok(d)}
pub fn manifest_at(root:&Path)->Result<Manifest>{let pointer=root.join("latest.json");if fs::symlink_metadata(&pointer).is_err_and(|e|e.kind()==io::ErrorKind::NotFound){return Err("no_release".into())}let env=read(&pointer,8192)?;verify_env(&env,&hex(PIN.trim())?)}
fn verify_env(raw:&[u8],pk:&[u8])->Result<Manifest>{
 let env:Envelope=serde_json::from_slice(raw).map_err(|_|invalid())?;let b=STANDARD.decode(env.payload).map_err(|_|invalid())?;let sig=STANDARD.decode(env.signature).map_err(|_|invalid())?;
 signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED,pk).verify(&b,&sig).map_err(|_|invalid())?;
 let m:Manifest=serde_json::from_slice(&b).map_err(|_|invalid())?;
 if m.schema!=1||m.product!="pocket-pc-remote"||m.version_code==0||m.version_code>i32::MAX as u32{return Err(invalid())}version(&m.version)?;
 for x in [&m.windows,&m.android]{if x.size==0||x.size>MAX||x.sha256.len()!=64||hex(&x.sha256)?.len()!=32{return Err(invalid())}}
 Ok(m)
}
pub fn bytes(root:&Path,b:&Blob,apk:bool)->Result<Vec<u8>>{
 let suffix=if apk{"apk"}else{"exe"};let v=read(&root.join(format!("{}.{}",b.sha256,suffix)),b.size)?;
 if v.len() as u64!=b.size||hash(&v)!=b.sha256{return Err(invalid())} Ok(v)
}
#[allow(dead_code)]
pub fn android_body()->Result<(Manifest,Vec<u8>)>{
 static GATE:Mutex<()>=Mutex::new(());let _lock=GATE.try_lock().map_err(|_|"busy".to_string())?;
 let root=feed_for(&app_dir()?)?;let m=manifest_at(&root)?;let b=bytes(&root,&m.android,true)?;Ok((m,b))
}
#[cfg(test)]
mod tests{
 use super::*;
 #[test]fn versions_are_unambiguous(){for s in ["1.0","1.02.4","1.1.1.2","a.1.2","-1.0.0","1.0.0x","1..2","+1.2.3"]{assert!(version(s).is_err())}assert!(version("1.12.0").unwrap()>version("1.2.10").unwrap());}
 #[test]fn tampered_signature_is_not_a_release(){assert!(verify_env(br#"{"payload":"e30=","signature":"AA=="}"#,&hex(PIN.trim()).unwrap()).is_err());}
}

#[cfg(test)]
mod signed_release_tests {
 use super::*; use ring::{rand::SystemRandom,signature::{self,KeyPair}};
 #[test]fn authentic_release_verifies_and_cross_key_or_modified_payload_fails(){
   let rng=SystemRandom::new();let pkcs=signature::EcdsaKeyPair::generate_pkcs8(&signature::ECDSA_P256_SHA256_FIXED_SIGNING,&rng).unwrap();
   let key=signature::EcdsaKeyPair::from_pkcs8(&signature::ECDSA_P256_SHA256_FIXED_SIGNING,pkcs.as_ref(),&rng).unwrap();
   let digest=hash(b"payload");let blob=serde_json::json!({"sha256":digest,"size":7});
   let mut m=serde_json::json!({"schema":1,"product":"pocket-pc-remote","version":"2.0.0","version_code":5,"windows":blob,"android":blob});
   let payload=serde_json::to_vec(&m).unwrap();let sig=key.sign(&rng,&payload).unwrap();
   let env=|b:&[u8]|serde_json::to_vec(&serde_json::json!({"payload":STANDARD.encode(b),"signature":STANDARD.encode(sig.as_ref())})).unwrap();
   assert_eq!(verify_env(&env(&payload),key.public_key().as_ref()).unwrap().version,"2.0.0");
   assert!(verify_env(&env(&payload),&hex(PIN.trim()).unwrap()).is_err());
   m["version"]="2.0.1".into();assert!(verify_env(&env(&serde_json::to_vec(&m).unwrap()),key.public_key().as_ref()).is_err());
 }
}

#[path="https_feed.rs"] mod https_feed;
pub enum Source{Offline(PathBuf),Online(https_feed::Channel)}
impl Source{
 pub fn from_install(d:&Path)->Result<Self>{
   let local=d.join("release-feed.txt");
   match fs::symlink_metadata(&local){Ok(_)=>return Ok(Self::Offline(feed_for(d)?)),Err(e) if e.kind()==io::ErrorKind::NotFound=>{},Err(_)=>return Err(invalid())}
   let config=d.join("update-channel.txt");
   let base=match fs::symlink_metadata(&config){Ok(_)=>String::from_utf8(read(&config,2048)?).map_err(|_|invalid())?,Err(e) if e.kind()==io::ErrorKind::NotFound=>option_env!("PCBUDDY_UPDATE_BASE").unwrap_or("https://github.com/xurdeeh/pc-buddy/releases/latest/download/").into(),Err(_)=>return Err(invalid())};
   let base=base.trim().trim_start_matches('\u{feff}').trim();if base.is_empty(){return Err("no_channel".into())}
   Ok(Self::Online(https_feed::Channel::parse(base)?))
 }
 pub fn manifest(&self)->Result<Manifest>{match self{Self::Offline(p)=>manifest_at(p),Self::Online(c)=>verify_env(&c.get("latest.json",8192)?,&hex(PIN.trim())?)}}
 pub fn asset(&self,b:&Blob,apk:bool)->Result<Vec<u8>>{match self{Self::Offline(p)=>bytes(p,b,apk),Self::Online(c)=>{let ext=if apk{"apk"}else{"exe"};let data=c.get(&format!("{}.{}",b.sha256,ext),b.size)?;if data.len() as u64!=b.size||hash(&data)!=b.sha256{return Err(invalid())}Ok(data)}}}
}