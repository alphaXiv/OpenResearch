fn main() {
    embed_agent_skills();
}

fn embed_agent_skills() {
    println!("cargo:rerun-if-changed=../../shipped-prompts/skills");
    let root = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("../../shipped-prompts/skills");

    let mut dirs: Vec<_> = std::fs::read_dir(&root)
        .expect("read shipped-prompts/skills")
        .map(|entry| entry.unwrap().path())
        .filter(|dir| dir.join("SKILL.md").is_file())
        .collect();
    dirs.sort();

    let mut out = String::from("&[\n");
    for dir in dirs {
        let name = dir.file_name().unwrap().to_str().unwrap();
        let mut files = Vec::new();
        collect_files(&dir, &mut files);
        files.sort();

        let mut resources = String::new();
        for file in files {
            println!("cargo:rerun-if-changed={}", file.display());
            let rel = file
                .strip_prefix(&dir)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/");
            if rel == "SKILL.md" {
                continue;
            }
            resources.push_str(&format!(
                "AgentSkillResource {{ path: {rel:?}, content: include_str!({:?}) }},\n",
                file.to_str().unwrap()
            ));
        }
        out.push_str(&format!(
            "AgentSkill {{ name: {name:?}, content: include_str!({:?}), resources: &[\n{resources}] }},\n",
            dir.join("SKILL.md").to_str().unwrap()
        ));
    }
    out.push(']');

    let path = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("agent_skills.rs");
    std::fs::write(path, out).expect("write agent_skills.rs");
}

fn collect_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read skill directory") {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy();
        if name.starts_with('.') || name == "__pycache__" {
            continue;
        }
        if path.is_dir() {
            collect_files(&path, out);
        } else {
            out.push(path);
        }
    }
}
