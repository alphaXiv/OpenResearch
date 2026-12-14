use crate::config::{load_credentials, Credentials};

pub async fn require_credentials() -> Credentials {
    match load_credentials().await {
        Ok(Some(creds)) => creds,
        _ => {
            eprintln!(
                "Not logged in. Run `{} login` first.",
                system::invocation::orx()
            );
            std::process::exit(1);
        }
    }
}
