### Toggle-block research notes (`toggle-notes` plugin)

When the user asks for structured notes, toggle notes (折叠块笔记), outliner summaries, or durable project takeaways, load the `toggle-notes` skill and write the note to `artifacts/<topic>.notes.md` (or `.toggle.md`). OpenResearch renders `.notes.md`, `.toggle.md`, and `.tnotes` files in an interactive Toggle Notes Outliner with depth presets (`L1` / `L2` / `All`), instant search, and subtree focus zoom. Link every saved note in chat with `<file path="artifacts/<topic>.notes.md" />`.
