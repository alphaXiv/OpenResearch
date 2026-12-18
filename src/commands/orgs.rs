use account::credentials::require_credentials;
use account::openresearch::OpenResearch;
use system::error::Result;
use system::output::print_table;

pub async fn run(args: crate::OrgsArgs) -> Result<()> {
    let creds = require_credentials().await?;
    let orgs = OpenResearch::new(&creds).orgs().await?.orgs;

    if args.json {
        println!("{}", serde_json::to_string_pretty(&orgs)?);
        return Ok(());
    }

    if orgs.is_empty() {
        println!("No organizations found for this account.");
        return Ok(());
    }

    let rows = orgs
        .iter()
        .map(|org| vec![org.id.clone(), org.name.clone()])
        .collect::<Vec<_>>();
    print_table(&["ID", "NAME"], &rows);
    Ok(())
}
