use crate::{InstanceCommand, InstanceCreateArgs, InstanceDeleteArgs, InstanceListArgs};
use account::credentials::require_credentials;
use account::openresearch::{CreateSandboxBody, OpenResearch, SandboxTarget};
use system::error::{anyhow, Result};

pub async fn run(args: crate::InstanceArgs) -> Result<()> {
    let creds = require_credentials().await?;
    match args.command {
        InstanceCommand::Create(create_args) => create(&creds, create_args).await,
        InstanceCommand::List(list_args) => list(&creds, list_args).await,
        InstanceCommand::Delete(delete_args) => delete(&creds, delete_args).await,
    }
}

async fn list(creds: &account::credentials::Credentials, args: InstanceListArgs) -> Result<()> {
    let sandboxes = OpenResearch::new(creds)
        .sandboxes(&args.org_id)
        .await?
        .sandboxes;
    if sandboxes.is_empty() {
        println!("No instances in org {}.", args.org_id);
        return Ok(());
    }
    for s in &sandboxes {
        let shape = match (&s.gpu, s.vcpu_count) {
            (Some(gpu), _) => format!("{} x{}", gpu, s.gpu_count.unwrap_or(1)),
            (None, Some(vcpus)) => format!("{vcpus} vcpus"),
            _ => "byom".to_string(),
        };
        let price = s
            .price_per_hour
            .map(|p| format!("  ${p:.2}/hr"))
            .unwrap_or_default();
        let endpoint = match (&s.ssh_username, &s.ssh_hostname, s.ssh_port) {
            (Some(user), Some(host), Some(port)) => format!("  {user}@{host}:{port}"),
            _ => String::new(),
        };
        println!("{}  {:<12}  {shape}{price}{endpoint}", s.id, s.status);
    }
    Ok(())
}

async fn delete(creds: &account::credentials::Credentials, args: InstanceDeleteArgs) -> Result<()> {
    OpenResearch::new(creds)
        .delete_sandbox(&args.sandbox_id)
        .await?;
    println!(
        "\u{2713} Termination requested for instance {}.",
        args.sandbox_id
    );
    Ok(())
}

async fn create(creds: &account::credentials::Credentials, args: InstanceCreateArgs) -> Result<()> {
    let target = if let Some(gpu) = &args.gpu {
        SandboxTarget::New {
            gpu: gpu.to_ascii_uppercase(),
            gpu_count: args.count.unwrap_or(1),
            disk_gb: args.disk.unwrap_or(100),
            provider: args.provider.clone(),
        }
    } else if let Some(cpu_flavor) = &args.cpu {
        SandboxTarget::NewCpu {
            cpu_flavor: cpu_flavor.clone(),
            vcpu_count: args.vcpus.unwrap_or(8),
        }
    } else {
        return Err(anyhow!(
            "Choose compute: --gpu <id> [--count N] [--disk GB] [--provider P], \
             or --cpu <cpu5c|cpu5g|cpu5m> [--vcpus 2|8|32]. \
             See `orx compute` for available GPUs."
        ));
    };

    let sandbox = OpenResearch::new(creds)
        .create_sandbox(&CreateSandboxBody {
            organization_id: args.org_id.clone(),
            rental_lease: None,
            target,
        })
        .await?
        .sandbox;

    println!("\u{2713} Instance requested");
    println!("  id:       {}", sandbox.id);
    println!("  status:   {}", sandbox.status);
    println!("  type:     {}", sandbox.machine_type);
    if let Some(provider) = &sandbox.provider_name {
        println!("  provider: {provider}");
    }
    match (&sandbox.gpu, sandbox.vcpu_count) {
        (Some(gpu), _) => {
            println!("  gpu:      {} x{}", gpu, sandbox.gpu_count.unwrap_or(1));
        }
        (None, Some(vcpus)) => println!("  vcpus:    {vcpus}"),
        _ => {}
    }
    if let Some(price) = sandbox.price_per_hour {
        println!("  price:    ${price:.2}/hr");
    }
    println!("\n  The box is provisioning; its SSH host appears once it's online.");

    Ok(())
}
