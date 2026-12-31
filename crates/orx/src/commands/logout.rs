use account::credentials::{clear_credentials, load_credentials};
use system::error::Result;

pub async fn run() -> Result<()> {
    if matches!(load_credentials().await, Ok(None)) && !account::alphaxiv::signed_in() {
        println!("Not logged in.");
        return Ok(());
    }
    clear_credentials().await?;
    account::alphaxiv::sign_out().await?;
    println!("\u{2713} Logged out. Local credentials removed.");
    Ok(())
}
