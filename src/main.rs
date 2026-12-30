use std::process::ExitCode;

// mimalloc handles a server's many small, short-lived allocations across threads faster than the system allocator...
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> ExitCode {
    let role = match std::env::args().nth(1).as_deref() {
        None | Some("serve") => "http",
        Some("huisie:work") => "worker",
        Some("huisie:tick") => "tick",
        _ => "cli",
    };
    let build = option_env!("HUISIE_BUILD_ID").unwrap_or("local");
    // Fly can split separate writes into separate log entries.
    let startup = format!("huisie role={role} build={build}\n");
    eprint!("{startup}");
    app::configure().run()
}
