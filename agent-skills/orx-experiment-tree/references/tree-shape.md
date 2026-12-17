# Choosing a parent

Which changes should the new experiment inherit? Inspect the candidate's
description, run and code before branching.

- Comparing learning rates? Branch each from the same starting point.
- Testing a wider model with the learning rate you just validated? Branch
  from the node with that rate so the comparison isolates model width.
- Suspect the wider model only helps at that rate? Repeat the width comparison
  at the old rate by branching from the earlier baseline.

A branch records which code a result builds on. Use the description to name
other experiments that motivated the test or supplied a comparison.
