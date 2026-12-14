use crate::commands::up::cmd;
use crate::error::Result;

pub fn run(args: &crate::SchemaArgs) -> Result<()> {
    if args.check_frozen {
        return cmd::check_frozen();
    }
    let schema = if args.frozen {
        cmd::frozen_schema()?
    } else {
        cmd::schema()?
    };
    println!("{}", serde_json::to_string_pretty(&schema)?);
    Ok(())
}
