use crate::error::Result;
use crate::plane::local_plane::ApiClient;

pub async fn run(args: crate::ProjectsArgs) -> Result<()> {
    let listed = ApiClient::discover()
        .await?
        .call(reqwest::Method::GET, "projects", None)
        .await?;
    let projects: Vec<&serde_json::Value> = listed["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|project| project["scratch"] != true)
        .collect();
    let text = |project: &serde_json::Value, key: &str| -> String {
        project[key].as_str().unwrap_or_default().to_owned()
    };

    if args.json {
        let rows: Vec<serde_json::Value> = projects
            .iter()
            .map(|project| {
                serde_json::json!({
                    "id": project["id"],
                    "name": project["name"],
                    "paperId": project["paperId"],
                    "path": project["path"],
                    "baselineBranch": project["baselineBranch"],
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }

    if projects.is_empty() {
        println!("No local projects found. Run `orx up` in a repository to add one.");
        return Ok(());
    }

    let id_width = projects
        .iter()
        .map(|project| text(project, "id").chars().count())
        .max()
        .unwrap_or(0);
    for project in projects {
        let id = text(project, "id");
        println!(
            "{id}{}  {}  {} · baseline {}",
            " ".repeat(id_width.saturating_sub(id.chars().count())),
            text(project, "name"),
            text(project, "path"),
            text(project, "baselineBranch"),
        );
    }
    Ok(())
}
