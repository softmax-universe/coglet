use std::io::{self, BufRead};
type Result<T> = std::result::Result<T, ()>;
fn invalid(_: &str) {}
#[path="metadata.rs"] mod metadata;
fn main() { for line in io::stdin().lock().lines() { let line=line.unwrap(); let mut x=line.split('\t'); let name=x.next().unwrap(); let path=x.next().unwrap(); let k=metadata::classify(name); let b=std::fs::read(path).unwrap(); println!("{} {} {} {}", k.git as u8,k.modules as u8,k.attributes as u8,metadata::attributes(&b).is_ok() as u8); } }
