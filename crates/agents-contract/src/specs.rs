use std::borrow::Cow;

use crate::options::{HarnessOptions, OptionChoice, PlanActivation};
use crate::{AgentCaps, AgentSpec, FailureCause};

const CODEX_REASONING_LEVELS: [&str; 4] = ["low", "medium", "high", "xhigh"];
const CODEX_SKILLS_DIR: &str = ".agents/skills";

pub static CODEX: AgentSpec = AgentSpec {
    id: Cow::Borrowed("codex"),
    name: Cow::Borrowed("OpenAI Codex"),
    caps: AgentCaps {
        steering: true,
        resume: true,
        compaction: true,
        one_shot_without_tools: true,
        one_shot_honours_model: true,
        forks_at_message: false,
        requires_model: false,
        fresh_branches: false,
        service_tiers: true,
        plan_reset: true,
        native_permissions: false,
        spells_variants: false,
        context_suffix: false,
        model_in_thread: true,
        watcher_catalog: true,
        skill_name_from_dir: false,
        skills_ignore_config_dir: false,
        flagship: Some(crate::Family::Sol),
    },
    options: codex_options,
    session_skills_dir: CODEX_SKILLS_DIR,
    skill_shim: Some(crate::playbook::CLAUDE_SKILL),
    login: Some(("codex login", &["login"])),
    update: Some(("codex update", &["update"])),
    plan_provider: Some("ChatGPT"),
    profile_prefix: Some("codex"),
    model_maker: Some("openai"),
    aliases: &[],
    sign_in_hosts: &["auth.openai.com"],
    wait_limit_secs: None,
    failure_kind_prefix: Some("codex_"),
    failure_kinds: &[("server_overloaded", FailureCause::Overloaded)],
};

fn codex_options() -> HarnessOptions {
    HarnessOptions::none()
        .with_permission_choices(
            vec![
                OptionChoice::described(
                    "ask",
                    "Ask for approval",
                    "Ask before commands that need elevated access",
                ),
                OptionChoice::described(
                    "approve-for-me",
                    "Approve for me",
                    "Codex reviews approval requests automatically",
                ),
                OptionChoice::described(
                    "full-access",
                    "Full access",
                    "Run without sandbox or approval prompts",
                ),
            ],
            "approve-for-me",
            PlanActivation::Command,
        )
        .with_reasoning_levels(&CODEX_REASONING_LEVELS)
}

const CLAUDE_EFFORT_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
const CLAUDE_SKILLS_DIR: &str = ".claude/skills";

pub static CLAUDE: AgentSpec = AgentSpec {
    id: Cow::Borrowed("claude-code"),
    name: Cow::Borrowed("Claude Code"),
    caps: AgentCaps {
        steering: true,
        resume: true,
        compaction: true,
        one_shot_without_tools: true,
        one_shot_honours_model: false,
        forks_at_message: true,
        fresh_branches: false,
        requires_model: false,
        service_tiers: false,
        plan_reset: false,
        native_permissions: false,
        spells_variants: false,
        context_suffix: true,
        model_in_thread: false,
        watcher_catalog: false,
        skill_name_from_dir: false,
        skills_ignore_config_dir: false,
        flagship: Some(crate::Family::Opus),
    },
    options: claude_options,
    session_skills_dir: CLAUDE_SKILLS_DIR,
    skill_shim: Some(crate::playbook::CLAUDE_SKILL),
    login: Some(("claude auth login", &["auth", "login"])),
    update: Some(("claude update", &["update"])),
    plan_provider: Some("Claude"),
    profile_prefix: Some("claude"),
    model_maker: Some("anthropic"),
    aliases: &["claude"],
    sign_in_hosts: &["claude.ai", "claude.com", "anthropic.com"],
    wait_limit_secs: None,
    failure_kind_prefix: Some("claude_"),
    failure_kinds: &[
        ("claude_signed_out", FailureCause::SignIn),
        ("claude_model_credits", FailureCause::ModelUnavailable),
        ("claude_usage_limit", FailureCause::UsageLimit),
        ("claude_model_limit", FailureCause::UsageLimit),
    ],
};

fn claude_options() -> HarnessOptions {
    HarnessOptions::none()
        .with_permission_choices(
            vec![
                OptionChoice::described("manual", "Manual", "Always ask before making changes"),
                OptionChoice::described(
                    "acceptEdits",
                    "Accept edits",
                    "Automatically accept all file edits",
                ),
                OptionChoice::described("plan", "Plan", "Create a plan before making changes"),
                OptionChoice::described("auto", "Auto", "Claude handles permission decisions"),
                OptionChoice::described(
                    "bypassPermissions",
                    "Bypass permissions",
                    "Accepts all permissions",
                ),
            ],
            "auto",
            PlanActivation::Permission,
        )
        .with_reasoning_levels(&CLAUDE_EFFORT_LEVELS)
}

const OPENCODE_SKILLS_DIR: &str = ".opencode/skills";

pub static OPENCODE: AgentSpec = AgentSpec {
    id: Cow::Borrowed("opencode"),
    name: Cow::Borrowed("OpenCode"),
    caps: AgentCaps {
        steering: true,
        resume: true,
        compaction: true,
        one_shot_without_tools: true,
        one_shot_honours_model: true,
        forks_at_message: false,
        requires_model: true,
        fresh_branches: false,
        service_tiers: false,
        plan_reset: false,
        native_permissions: false,
        spells_variants: false,
        context_suffix: false,
        model_in_thread: false,
        watcher_catalog: false,
        skill_name_from_dir: false,
        skills_ignore_config_dir: false,
        flagship: None,
    },
    options: opencode_options,
    session_skills_dir: OPENCODE_SKILLS_DIR,
    skill_shim: Some(crate::playbook::CLAUDE_SKILL),
    login: Some(("opencode auth login", &["auth", "login"])),
    update: Some(("opencode upgrade", &["upgrade"])),
    plan_provider: None,
    profile_prefix: None,
    model_maker: None,
    aliases: &[],
    sign_in_hosts: &[],
    wait_limit_secs: None,
    failure_kind_prefix: None,
    failure_kinds: &[],
};

fn opencode_options() -> HarnessOptions {
    HarnessOptions::none().with_permission_choices(
        vec![
            OptionChoice::described("manual", "Manual", "Always ask before making changes"),
            OptionChoice::described(
                "auto",
                "Auto",
                "Uses the same model to review each command, and asks you when unsure",
            ),
            OptionChoice::described(
                "auto-approve",
                "Full access",
                "Approve every request without asking, except actions you have denied",
            ),
        ],
        "auto-approve",
        PlanActivation::Command,
    )
}

const CURSOR_SKILLS_DIR: &str = ".cursor/skills";

pub static CURSOR: AgentSpec = AgentSpec {
    id: Cow::Borrowed("cursor"),
    name: Cow::Borrowed("Cursor"),
    caps: AgentCaps {
        steering: false,
        resume: true,
        compaction: true,
        one_shot_without_tools: false,
        one_shot_honours_model: true,
        forks_at_message: false,
        fresh_branches: false,
        requires_model: false,
        service_tiers: false,
        plan_reset: false,
        native_permissions: false,
        spells_variants: true,
        context_suffix: false,
        model_in_thread: false,
        watcher_catalog: false,
        skill_name_from_dir: false,
        skills_ignore_config_dir: true,
        flagship: None,
    },
    options: cursor_options,
    session_skills_dir: CURSOR_SKILLS_DIR,
    skill_shim: Some(crate::playbook::CLAUDE_SKILL),
    login: Some(("agent login", &["login"])),
    update: Some(("agent update", &["update"])),
    plan_provider: None,
    profile_prefix: None,
    model_maker: None,
    aliases: &[],
    sign_in_hosts: &["cursor.com"],
    wait_limit_secs: None,
    failure_kind_prefix: Some("cursor_"),
    failure_kinds: &[],
};

fn cursor_options() -> HarnessOptions {
    HarnessOptions::none().with_permission_choices(
        vec![
            OptionChoice::described("ask", "Ask", "Answer questions without changing files"),
            OptionChoice::described("auto", "Auto", "Allow commands unless explicitly denied"),
            OptionChoice::described(
                "full-access",
                "Full access",
                "Allow commands and disable the sandbox",
            ),
        ],
        "auto",
        PlanActivation::Command,
    )
}

pub static ANTIGRAVITY: AgentSpec = AgentSpec {
    id: Cow::Borrowed("antigravity"),
    name: Cow::Borrowed("Google Antigravity"),
    caps: AgentCaps {
        steering: true,
        resume: true,
        compaction: true,
        one_shot_without_tools: false,
        one_shot_honours_model: true,
        requires_model: false,
        forks_at_message: false,
        fresh_branches: false,
        service_tiers: false,
        plan_reset: false,
        native_permissions: true,
        spells_variants: true,
        context_suffix: false,
        model_in_thread: false,
        watcher_catalog: false,
        skill_name_from_dir: true,
        skills_ignore_config_dir: false,
        flagship: None,
    },
    options: antigravity_options,
    session_skills_dir: ACP_SKILLS_DIR,
    skill_shim: Some(crate::playbook::CLAUDE_SKILL),
    login: Some(("agy", &[])),
    update: Some(("agy update", &["update"])),
    plan_provider: None,
    profile_prefix: None,
    model_maker: Some("google"),
    aliases: &["agy"],
    sign_in_hosts: &[],
    wait_limit_secs: Some(170),
    failure_kind_prefix: None,
    failure_kinds: &[],
};

fn antigravity_options() -> HarnessOptions {
    HarnessOptions::none().with_permission_choices(
        vec![
            OptionChoice::described(
                "default",
                "Ask for approval",
                "Ask before changes; allow read-only planning",
            ),
            OptionChoice::described(
                "bypass",
                "Bypass permissions",
                "Allow commands and skip tool confirmation prompts",
            ),
        ],
        "bypass",
        PlanActivation::Command,
    )
}

const ACP_SKILLS_DIR: &str = ".agents/skills";

pub static ACP: AgentSpec = AgentSpec {
    id: Cow::Borrowed("acp"),
    name: Cow::Borrowed("ACP"),
    caps: AgentCaps {
        steering: false,
        resume: true,
        compaction: false,
        one_shot_without_tools: false,
        one_shot_honours_model: true,
        requires_model: false,
        forks_at_message: false,
        fresh_branches: true,
        service_tiers: false,
        plan_reset: false,
        native_permissions: false,
        spells_variants: false,
        context_suffix: false,
        model_in_thread: false,
        watcher_catalog: false,
        skill_name_from_dir: false,
        skills_ignore_config_dir: false,
        flagship: None,
    },
    options: acp_options,
    session_skills_dir: ACP_SKILLS_DIR,
    skill_shim: None,
    login: None,
    update: None,
    plan_provider: None,
    profile_prefix: None,
    model_maker: None,
    aliases: &[],
    sign_in_hosts: &[],
    wait_limit_secs: None,
    failure_kind_prefix: None,
    failure_kinds: &[],
};

fn acp_options() -> HarnessOptions {
    HarnessOptions {
        permission_modes: vec![
            OptionChoice::described("ask", "Ask", "Ask before actions that need approval"),
            OptionChoice::described(
                "auto-approve",
                "Full access",
                "Approve each request without asking, except ones that can only be allowed permanently",
            ),
        ],
        default_permission_mode: Some("ask".into()),
        ..HarnessOptions::none()
    }
}
