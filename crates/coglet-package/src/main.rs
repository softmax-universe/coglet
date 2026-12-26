//! `coglet build` for hosts that only need the package, such as `coglet-seat`
//! games: no runtime and no engine to build.
use anyhow::{Context, Result, bail, ensure};
use std::{collections::BTreeMap, ffi::OsString, path::Path};

const FLAGS: [&str; 6] = [
    "--wasm",
    "--manifest",
    "--source-tree",
    "--recipe",
    "--policy",
    "--output",
];
const USAGE: &str = "usage: coglet-package --wasm FILE --manifest FILE --source-tree HASH \
                     --recipe FILE --policy FILE --output DIR";

fn run(args: impl IntoIterator<Item = OsString>) -> Result<serde_json::Value> {
    let mut args = args.into_iter();
    let mut values = BTreeMap::new();
    while let Some(arg) = args.next() {
        let Some(flag) = FLAGS.into_iter().find(|flag| arg == *flag) else {
            bail!("unexpected argument {arg:?}\n{USAGE}");
        };
        let value = args
            .next()
            .with_context(|| format!("{flag} needs a value\n{USAGE}"))?;
        ensure!(
            values.insert(flag, value).is_none(),
            "{flag} given twice\n{USAGE}"
        );
    }
    let value = |flag: &str| {
        values
            .get(flag)
            .with_context(|| format!("missing {flag}\n{USAGE}"))
    };
    let path = |flag: &str| value(flag).map(Path::new);
    coglet_package::build(
        path("--wasm")?,
        path("--manifest")?,
        value("--source-tree")?
            .to_str()
            .context("--source-tree is not UTF-8")?,
        path("--recipe")?,
        path("--policy")?,
        path("--output")?,
        coglet_package::admit,
    )
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    println!("{}", run(args)?);
    Ok(())
}
