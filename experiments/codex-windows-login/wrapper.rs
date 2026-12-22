use std::process::{Command, exit};
fn main() {
    let real = std::env::var_os("REAL_CODEX").expect("REAL_CODEX");
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|a| a == "login") && args.len() == 1 {
        args.push("--device-auth".into());
        args.push("--experimental_issuer".into());
        args.push(std::env::var_os("FAKE_ISSUER").expect("FAKE_ISSUER"));
    }
    let status = Command::new(real).args(args).status().expect("codex runs");
    exit(status.code().unwrap_or(1));
}
