---
name: toggle-notes
description: "Write and organize collapsible toggle-block research notes (.notes.md / .toggle.md) in the artifacts directory. Use when the user asks for toggle notes (折叠块笔记), outliner notes, structured meeting/experiment takeaways, or hierarchical knowledge capture."
---

# Toggle-Block Research Notes

Write durable hierarchical notes to `artifacts/<topic>.notes.md` so OpenResearch opens them in the interactive **Toggle Notes Outliner** (supporting `L1`/`L2`/`All` depth controls, live search filtering, callouts, compact tables, and subtree zoom).

## Authoring Rules

1. **Put conclusions in toggle summaries.** Each `<summary>` line should state the takeaway in plain, direct language rather than a vague section label.
2. **Keep hierarchy crisp (2–3 levels).** Wrap child `<details>` inside `>` blockquotes (`> >` for level 3) so the file also degrades gracefully in any standard Markdown viewer.
3. **Keep tables compact (at most 3 columns).** Place detailed explanations in child toggle blocks below the table rather than wide cells.
4. **Use GitHub callouts (`> [!TIP]`, `> [!IMPORTANT]`, `> [!WARNING]`)** sparingly inside toggle bodies to highlight key decisions or risks.

## Template (`artifacts/<topic>.notes.md`)

```markdown
# Project / Study Title

One-sentence executive summary of the central finding or decision.

<details>
<summary>Core Finding: Method A reduces latency by 38% at equal accuracy</summary>

> [!IMPORTANT]
> Verified across 3 seeds; memory overhead stays under 4%.

| Variant | Accuracy | Latency |
| --- | --- | --- |
| Baseline | 81.2% | 42 ms |
| Method A | 81.5% | 26 ms |

> <details>
> <summary>├─ Why Method A is faster</summary>
>
> Fuses the projection and gating passes, removing two intermediate memory round-trips.
>
> > <details>
> > <summary>└─ Failure mode at batch size 1</summary>
> >
> > Kernel launch overhead dominates below 256 tokens; keep the un-fused path for single-token decode.
> >
> > </details>
>
> </details>
>
> <details>
> <summary>└─ Next experiment to run</summary>
>
> Sweep sequence lengths 2k–16k to locate the exact crossover point.
>
> </details>

</details>
```

After writing `artifacts/<topic>.notes.md`, cite it in chat with `<file path="artifacts/<topic>.notes.md" />`.
