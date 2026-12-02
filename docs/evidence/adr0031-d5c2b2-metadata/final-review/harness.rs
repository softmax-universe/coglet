type Result<T> = std::result::Result<T, ()>;
fn invalid(_: &str) {}
mod modules;
mod metadata;
use std::io::{self, BufRead, Write};
fn main() {
 let mut out=io::BufWriter::new(io::stdout().lock());
 for line in io::stdin().lock().lines() {
  let line=line.unwrap(); let mut fields=line.splitn(3, ' ');
  let name=fields.next().unwrap(); let mode=fields.next().unwrap();
  let bytes:Vec<u8>=fields.next().unwrap().as_bytes().chunks_exact(2).map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(),16).unwrap()).collect();
  let kind=metadata::classify(name);
  let ok=!(kind.git || ((kind.modules||kind.attributes)&&mode=="40000")) && (!kind.modules || modules::check(&bytes)) && (!kind.attributes || metadata::attributes(&bytes).is_ok());
  writeln!(out,"{}",u8::from(ok)).unwrap();out.flush().unwrap();
 }
}
