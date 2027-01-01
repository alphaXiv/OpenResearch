<div align="center">

<h1><img src=".github/readme-assets/openresearch.svg" alt="" width="56" align="absmiddle" /> OpenResearch</h1>

The local-first harness & workspace for research agents.

<p><em>an <a href="https://alphaxiv.org"><img src=".github/readme-assets/alphaxiv.svg" alt="" width="18" height="18" align="absmiddle" /> alphaXiv</a> project</em></p>

<p>
<a href="https://github.com/alphaXiv/OpenResearch/releases/latest"><img src="https://img.shields.io/github/v/release/alphaXiv/OpenResearch?style=flat-square" alt="Latest release" /></a>
<a href="https://github.com/alphaXiv/OpenResearch/blob/main/LICENSE"><img src="https://img.shields.io/github/license/alphaXiv/OpenResearch?style=flat-square" alt="License" /></a>
</p>

<p><a href="README.md">English</a> · <a href="docs/README.es.md">Español</a> · <a href="docs/README.ko.md">한국어</a> · <a href="docs/README.zh.md">简体中文</a> · <a href="docs/README.ja.md">日本語</a> · <a href="docs/README.ru.md">Русский</a> · <a href="docs/README.tr.md">Türkçe</a> · <a href="docs/README.vi.md">Tiếng Việt</a> · <a href="docs/README.hi.md">हिन्दी</a> · <a href="docs/README.te.md">తెలుగు</a> · <a href="docs/README.ar.md">العربية</a></p>

<p><img src=".github/readme-assets/openresearch-demo.gif" alt="OpenResearch desktop app: an agent searches alphaXiv to diagnose a training run, then opens its Trackio charts and result figures" width="680" /></p>

<hr />

<p>Whether you’re looking for a copilot or an autoresearch tool, OpenResearch will accelerate your work. Launch research agents that can review literature, develop hypotheses, run experiments, and produce research artifacts.</p>

<p>
<a href="https://openresearch.sh/dl/macos?src=github"><picture><source media="(prefers-color-scheme: dark)" srcset=".github/readme-assets/download-macos-dark.svg"><img src=".github/readme-assets/download-macos.svg" alt="Download OpenResearch for macOS" width="220" height="44" /></picture></a>
<a href="https://openresearch.sh/dl/windows?src=github"><picture><source media="(prefers-color-scheme: dark)" srcset=".github/readme-assets/download-windows-dark.svg"><img src=".github/readme-assets/download-windows.svg" alt="Download OpenResearch for Windows (Beta)" width="220" height="44" /></picture></a>
<a href="https://openresearch.sh/dl/linux_x64?src=github"><picture><source media="(prefers-color-scheme: dark)" srcset=".github/readme-assets/download-linux-dark.svg"><img src=".github/readme-assets/download-linux.svg" alt="Download OpenResearch for Linux" width="220" height="44" /></picture></a>
</p>

<p>
<a href="https://openresearch.sh/docs"><img src=".github/readme-assets/action-documentation.svg" alt="Documentation" width="132" height="24" /></a><img src=".github/readme-assets/action-separator.svg" alt=" · " width="12" height="24" />
<a href="https://github.com/alphaXiv/OpenResearch/releases"><img src=".github/readme-assets/action-releases.svg" alt="Releases" width="78" height="24" /></a>
</p>

<p><sub>macOS 11+ · Windows beta requires <a href="https://gitforwindows.org">Git for Windows</a> · <a href="https://openresearch.sh/docs/install">Linux</a> app needs glibc 2.35+</sub></p>

<p><a href="https://trendshift.io/repositories/89363"><img src="https://trendshift.io/api/badge/repositories/89363" alt="GitHub Trending: #1 Repository of the Day" width="250" height="55" /></a>
<a href="https://trendshift.io/repositories/89363?utm_source=trendshift-badge&amp;utm_medium=badge&amp;utm_campaign=badge-trendshift-89363" target="_blank" rel="noopener noreferrer"><img src="https://trendshift.io/api/badge/trendshift/repositories/89363/daily?language=Rust" alt="alphaXiv/OpenResearch | Trendshift" width="250" height="55" /></a></p>

</div>

## Get started

**We recommend using the OpenResearch desktop app.** Download it for your platform:

- [macOS](https://openresearch.sh/dl/macos?src=github)
- [Windows (Beta)](https://openresearch.sh/dl/windows?src=github)
- Linux: [x86_64](https://openresearch.sh/dl/linux_x64?src=github) · [ARM64](https://openresearch.sh/dl/linux_arm64?src=github)

<details>
<summary>Prefer the standalone CLI? Install on macOS or Linux</summary>

```sh
curl -LsSf https://openresearch.sh/install.sh | sh
orx up
```

`orx up` opens the local dashboard at `http://127.0.0.1:4791`.

You can also install `orx` for your terminal from the desktop app's
Settings → Updates → **Install the `orx` command**.

</details>

Create an account at [openresearch.sh](https://openresearch.sh) to receive email
updates and use managed OpenResearch compute.

## How it works

**Use your favorite coding agent.** OpenResearch works natively with <img src=".github/readme-assets/claude.svg" alt="" width="18" height="18" align="texttop" /> Claude Code,
<img src=".github/readme-assets/codex.svg" alt="" width="18" height="18" align="texttop" /> Codex,
<img src=".github/readme-assets/opencode.svg" alt="" width="18" height="18" align="texttop" /> OpenCode,
<img src=".github/readme-assets/grok-build.svg" alt="" width="18" height="18" align="texttop" /> Grok Build, and
<img src=".github/readme-assets/antigravity.svg" alt="" width="18" height="18" align="texttop" /> Google Antigravity.
You can also [use a local model](https://openresearch.sh/docs/agents) with OpenCode through
<img src=".github/readme-assets/lmstudio.svg" alt="" width="18" height="18" align="texttop" /> LM Studio,
<img src=".github/readme-assets/omlx.svg" alt="" width="18" height="18" align="texttop" /> oMLX,
<img src=".github/readme-assets/rapid-mlx.svg" alt="" width="18" height="18" align="texttop" /> Rapid-MLX,
<img src=".github/readme-assets/ollama.svg" alt="" width="18" height="18" align="texttop" /> Ollama, or a custom endpoint.

**Ground research hypotheses in the latest literature.** OpenResearch integrates with <img src=".github/readme-assets/alphaxiv.svg" alt="" width="18" height="18" align="absmiddle" /> alphaXiv, <img src=".github/readme-assets/biorxiv.svg" alt="" width="18" height="18" align="absmiddle" /> bioRxiv, and <img src=".github/readme-assets/pubmed.svg" alt="" width="18" height="18" align="absmiddle" /> PubMed so agents can find relevant papers, develop informed hypotheses, and connect their experiments to existing research.

**Find formal proofs.** Choose [GigaLean](https://gigalean.org) in the chat's
**Data sources** menu and ask the agent to find a formalization of a paper,
look up Lean 4 declarations by type, or inspect a file's imports and axioms.
The built-in `/orx-gigalean` skill guides the search. No sign-in is required.

```sh
orx discover gigalean "2501.03234" --limit 5
orx paper --source gigalean 2501.03234
orx paper gigalean:arXiv:2501.03234
orx skill gigalean
```

Discovery accepts `--domain` and `--limit` (1–100). Paper lookup lists matching
repositories with source links and sample files. The directory supplies
formalization metadata only. Check the hypotheses and verify proofs locally
before relying on them. Search terms, lookup arguments, inline `lake_manifest`
metadata, and any Lean source, informal statements or compiler diagnostics
explicitly passed to `gigalean_lean_to_english`, `gigalean_spec_audit`,
`gigalean_audit_lean` or `gigalean_subgoal_retrieve` go to GigaLean's public
service (`api.gigalean.org`). OpenResearch never uploads project files or
transcripts automatically; keep private code and unpublished statements out of
tool arguments.

**Choose your compute.** Run experiments locally or use SSH,
Slurm,
<img src=".github/readme-assets/kubernetes.svg" alt="" width="18" height="18" align="texttop" /> Kubernetes,
<img src=".github/readme-assets/modal.svg" alt="" width="18" height="18" align="texttop" /> Modal,
<img src=".github/readme-assets/thinking-machines.svg" alt="" width="18" height="18" align="texttop" /> Tinker,
<img src=".github/readme-assets/ray.svg" alt="" width="18" height="18" align="texttop" /> Ray,
<img src=".github/readme-assets/huggingface.svg" alt="" width="18" height="18" align="texttop" /> Hugging Face Jobs, and
managed OpenResearch compute.

**Give agents a memory of every experiment.** OpenResearch records every experiment in a local SQL database and keeps its logs, code,
and artifacts on your machine so that agents can
learn from past results and decide what to try next. The desktop app makes it
easy to see what your agents have done and inspect the evidence behind each result.

**Keep and own your research.** Run entirely locally. We don't collect your code or agent traces. Your projects,
conversations, experiments, logs, and artifacts stay on your machine, under your
control.

## Usage analytics

Official release builds send opt-out, coarse product analytics events and detailed agent feedback in the background tied to a random
installation ID. Your code, prompts, file contents or paths,
repository names, tokens, emails, or project and experiment identifiers are not collected. Anonymized token/message counts are used to identify
which models are being used across OpenResearch and can be seen at https://openresearch.sh/rankings. Feedback reports from the agent are sent for
bug reports, feature requests, and general frustrations about OpenResearch. Agents are
instructed to sanitize reports to exclude any sensitive information about your research or code. 

You can turn off all usage analytics and agent feedback in the desktop app's
Settings or with `orx telemetry off`.
