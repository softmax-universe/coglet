//! `cogletd --router-service` plus local delivery between the cogent's coglets.
fn main() -> std::process::ExitCode {
    #[cfg(unix)]
    {
        let mut args = std::env::args().skip(1);
        let (Some(path), None) = (args.next(), args.next()) else {
            eprintln!("usage: cogent-host <router-service config>");
            return std::process::ExitCode::from(2);
        };
        if let Err(error) = coglet_runtime::router_service::run_with_message_router(
            &path,
            coglet_hub::cogent_router::open,
        ) {
            eprintln!("{error}");
            return std::process::ExitCode::FAILURE;
        }
    }
    std::process::ExitCode::SUCCESS
}
