#![allow(dead_code, unused_imports)]
extern crate self as hex;
type Result<T> = std::result::Result<T, ()>;
fn invalid(_: &str) {}
fn resource(_: &str) {}
struct Job;
pub fn decode_to_slice(text: &[u8], out: &mut [u8])->Result<()> {
 if text.len()!=out.len()*2 {return Err(())}
 for (slot,p) in out.iter_mut().zip(text.chunks_exact(2)) {
  *slot=u8::from_str_radix(std::str::from_utf8(p).map_err(|_|())?,16).map_err(|_|())?;
 } Ok(())
}
fn decode(s:&str)->Vec<u8> {let mut b=vec![0;s.len()/2];decode_to_slice(s.as_bytes(),&mut b).unwrap();b}
mod pack {
 pub type Objects=std::collections::BTreeMap<[u8;20], Object>;
 pub struct Object {pub oid:[u8;20],pub kind:&'static str,pub bytes:Vec<u8>}
}
#[path="tree_integrity.rs"] mod tree;
mod strict;
use std::io::{self, BufRead, Write};
fn main() {
 let mut out=io::BufWriter::new(io::stdout().lock());
 for line in io::stdin().lock().lines() {
  let line=line.unwrap();let mut objects=pack::Objects::new();
  for item in line.split('|') {
   let mut f=item.splitn(3, ':');
   let kind=match f.next().unwrap(){"blob"=>"blob","tree"=>"tree","commit"=>"commit",_=>panic!()};
   let id: [u8;20]=decode(f.next().unwrap()).try_into().unwrap();
   let bytes=decode(f.next().unwrap());objects.insert(id,pack::Object{oid:id,kind,bytes});
  }
  writeln!(out,"{}",u8::from(strict::check(&objects).is_ok())).unwrap();out.flush().unwrap();
 }
}
