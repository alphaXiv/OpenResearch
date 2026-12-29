#[cfg(unix)]
mod delivery;
#[cfg(unix)]
mod exec;
#[cfg(unix)]
mod kernel;
#[cfg(unix)]
mod serve;
#[cfg(unix)]
mod wrap;

#[cfg(unix)]
fn main() {
    use std::path::Path;
    let args: Vec<_> = std::env::args().collect();
    let result = match args.get(1).map(String::as_str) {
        Some("wrap") if args.len() == 3 => wrap::wrap(Path::new(&args[2]), false),
        Some("wrap") if args.len() == 4 && args[2] == "--keep-awake" => {
            wrap::wrap(Path::new(&args[3]), true)
        }
        Some("keep") if args.len() == 3 => keeper::run(Path::new(&args[2])),
        Some("check-run") if args.len() == 3 => supervisor_shared::folder::has_live_processes(Path::new(&args[2])).map(|busy| {
            println!("{}", if busy { "busy" } else { "idle" });
        }),
        Some("serve") if args.len() == 4 && args[2] == "--root" => {
            serve::serve(&args[3])
        }
        Some("verify-self") if args.len() == 3 => (|| {
            let actual = supervisor_shared::files::sha(&std::fs::read(std::env::current_exe()?)?);
            if actual == args[2] {
                Ok(())
            } else {
                Err(std::io::Error::other("binary digest mismatch"))
            }
        })(),
        _ => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "usage: orx-host serve --root ROOT | wrap [--keep-awake] RUN_DIR | keep KEEPER_DIR | check-run RUN_DIR | verify-self SHA256",
        )),
    };
    if let Err(error) = result {
        eprintln!("orx-host: {error}");
        std::process::exit(1);
    }
}

#[cfg(not(unix))]
fn main() {
    eprintln!("orx-host requires a Unix host");
    std::process::exit(1);
}
