# Set up once per project

Vendor the style module next to the figure scripts so a figure stays
reproducible after this session ends:

```sh
mkdir -p figs && orx skill figures/assets/orx_figstyle.py > figs/orx_figstyle.py
```

That works from any directory. Vendor it next to whichever destination the
script lives in: a report's script under the artifacts directory needs its own
copy there, or the import fails. Check the file is non-empty before importing
it, since the redirect creates the target before the lookup runs.

The Python plotting templates use `matplotlib` and `numpy`. Add them to the
project's dependencies if they are missing, and run the script in the project
environment:

```sh
uv add matplotlib numpy
uv run figs/loss_curve.py
```
