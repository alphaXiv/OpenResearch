pub const RESEARCH_TOOLS: &[&str] = &[
    "answer_pdf_queries",
    "get_paper_content",
    "read_files_from_github_repository",
    "discover_papers",
    "find_researchers",
    "get_researcher",
    "get_researcher_papers",
    "resolve_researchers",
    "get_hot_feed",
];
pub const LIBRARY_READ_TOOLS: &[&str] =
    &["list_library", "list_annotated_papers", "get_paper_notes"];
pub const WRITE_TOOLS: &[&str] = &["save_papers_to_folder", "create_folder"];
pub const INSTRUCTIONS: &str = "alphaXiv tools research papers and researchers. Library tools read the user's saved folders, notes and highlights and need alphaXiv sign-in on the computer running this chat, or on the laptop connected to it. Save papers or create folders only when requested. Want to read, Reading and Completed are folders, not exclusive states. Link papers as https://www.alphaxiv.org/abs/<arXiv id>.";
