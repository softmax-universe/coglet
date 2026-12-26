//! The model gateway as a child process of its host. See `coglet_llm::stdio`.
use std::io::{BufRead, Write};

fn main() -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    let mut lines = std::io::stdin().lock().lines();
    let config = lines
        .next()
        .ok_or("missing configuration line")?
        .map_err(io)?;
    let mut out = std::io::stdout().lock();
    let mut host = match coglet_llm::stdio::Host::open(&config) {
        Ok(host) => host,
        Err(error) => {
            writeln!(out, "{}", serde_json::json!({ "error": error })).map_err(io)?;
            return Err(error);
        }
    };
    writeln!(out, "{{\"ready\":true}}").map_err(io)?;
    out.flush().map_err(io)?;
    for line in lines {
        writeln!(out, "{}", host.handle(&line.map_err(io)?)).map_err(io)?;
        out.flush().map_err(io)?;
    }
    Ok(())
}
