// Disposable read-only product probe; compile against unmodified coglet-fs.
use coglet_fs::{DiskStore, Snapshot};
use std::{collections::BTreeMap, path::PathBuf};
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let n: usize = args[1].parse().unwrap();
    let mode = &args[2];
    let root = PathBuf::from(&args[3]);
    let payload = vec![42; 1024 * 1024];
    let files = (0..n).map(|i| (format!("/data/alias-{i:03}"), payload.clone())).collect::<BTreeMap<_,_>>();
    let snapshot = Snapshot::from_files(files).unwrap();
    let store = DiskStore::open(&root).unwrap();
    match mode.as_str() {
        "initial" => { store.flush(&snapshot, None).unwrap(); }
        "repeat" => { store.flush(&snapshot, Some(&snapshot.tree_hash())).unwrap(); }
        "recover" => {
            let recovered = store.recover().unwrap().unwrap();
            assert_eq!(recovered.tree_hash(), snapshot.tree_hash());
            assert_eq!(recovered.files().count(), n);
            for (_, bytes) in recovered.files() { assert_eq!(bytes, payload); }
        }
        _ => panic!("expected initial, repeat or recover"),
    }
    assert_eq!(std::fs::read_dir(root.join("blobs")).unwrap().count(), 1);
    println!("paths={n} mode={mode} persisted_blobs=1");
}
