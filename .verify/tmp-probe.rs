fn main(){ println!("env={:?} std={:?}",std::env::var("TMPDIR"),std::env::temp_dir()); }
