#!/usr/bin/env python3
"""Moves ui/src into its new folders and rewrites imports. Usage: move.py [repo root]. Does nothing to files already moved."""
import functools, os, posixpath, re, subprocess, sys
open = functools.partial(open, encoding='utf-8', newline='')
root = sys.argv[1] if len(sys.argv) > 1 else '.'
mapfile = os.path.join(os.path.dirname(os.path.abspath(__file__)), 'map.tsv')
src = os.path.join(root, 'ui/src')
M = dict(l.rstrip("\r\n").split('\t') for l in open(mapfile))
def git(*a): return subprocess.run(['git', '-C', root, *a], check=True, capture_output=True, encoding='utf-8').stdout
tracked = [p[len('ui/src/'):] for p in git('ls-files', 'ui/src').split('\n') if p]
old_files = set(tracked)
new_of = lambda p: M.get(p, p)
EXT = ['', '.ts', '.tsx', '.js', '/index.ts', '/index.tsx']
def resolve(base_dir, spec):
    q = ''
    m = re.match(r'^(.*?)(\?.*)?$', spec); spec, q = m.group(1), m.group(2) or ''
    p = posixpath.normpath(posixpath.join(base_dir, spec))
    for e in EXT:
        if p + e in old_files: return p + e, e, q
    if p.startswith('paraglide/') or p == 'paraglide': return p, '', q   # generated, untracked
    return None, None, q
SPEC = re.compile(r'''(\bfrom\s*|\bimport\s*\(\s*|\bimport\s+)(["'])(\.\.?/[^"']*|\.\.?)\2''')
URL = re.compile(r'''(new URL\(\s*)(["'])(\.\.?/[^"']*)\2(\s*,\s*import\.meta\.url)''')
unresolved = []
def rewrite(text, old_path, alias_ok=True, new_path=None):
    base = posixpath.dirname(old_path)
    def sub(m):
        tgt, ext, q = resolve(base, m.group(3))
        if tgt is None: unresolved.append((old_path, m.group(3))); return m.group(0)
        n = new_of(tgt)
        if ext and not m.group(3).split('?')[0].endswith(ext): n = n[:-len(ext)] if not ext.startswith('/') else n[:-len(ext)]
        if posixpath.dirname(n) == posixpath.dirname(new_path): return f'{m.group(1)}{m.group(2)}./{posixpath.basename(n)}{q}{m.group(2)}'
        return f'{m.group(1)}{m.group(2)}@/{n}{q}{m.group(2)}'
    def url(m):
        tgt, ext, q = resolve(base, m.group(3))
        if tgt is None: return m.group(0)
        rel = posixpath.relpath(new_of(tgt), posixpath.dirname(new_path))
        if not rel.startswith('.'): rel = './' + rel
        return f'{m.group(1)}{m.group(2)}{rel}{m.group(2)}{m.group(4)}'
    return URL.sub(url, SPEC.sub(sub, text))
edits = {}
for p in tracked:
    if not p.endswith(('.ts', '.tsx')) or '.gen.' in p or p.startswith('paraglide/'): continue
    full = os.path.join(src, p); s = open(full).read()
    t = rewrite(s, p, new_path=new_of(p))
    if t != s: edits[p] = t
for p, t in edits.items(): open(os.path.join(src, p), 'w').write(t)
for o, n in sorted(M.items()):
    if o in old_files:
        os.makedirs(os.path.dirname(os.path.join(src, n)), exist_ok=True)
        git('mv', 'ui/src/' + o, 'ui/src/' + n)
for folder, _, _ in os.walk(src, topdown=False):
    if not os.listdir(folder): os.rmdir(folder)
tw = os.path.join(src, 'css/tailwind.css')
if os.path.exists(tw):
    s = open(tw).read()
    s = s.replace('@source "../index.html"', '@source "../../index.html"').replace('@source "../public/', '@source "../../public/').replace('@source ".";', '@source "..";')
    open(tw, 'w').write(s)
def outside(path, fn):
    f = os.path.join(root, path)
    if os.path.exists(f):
        s = open(f).read(); t = fn(s)
        if t != s: open(f, 'w').write(t)
OUT = re.compile(r'''(["'])((?:\.\./)+)(ui/)?src/([^"']+)\1''')
def fix_out(s, alias):
    def sub(m):
        if not alias and not m.group(3): return m.group(0)
        tgt, ext, q = resolve('', m.group(4))
        if tgt is None: return m.group(0)
        n = new_of(tgt)
        if ext and not m.group(4).split('?')[0].endswith(ext): n = n[:-len(ext)]
        return f'{m.group(1)}@/{n}{q}{m.group(1)}' if alias else f'{m.group(1)}{m.group(2)}{m.group(3) or ""}src/{n}{q}{m.group(1)}'
    return OUT.sub(sub, s)
for p in git('ls-files', 'ui/gallery').split('\n'):
    if p.endswith(('.ts', '.tsx')): outside(p, lambda s: fix_out(s, True))
for p in git('ls-files', 'e2e').split('\n'):
    if p.endswith('.ts'): outside(p, lambda s: fix_out(s, False))
outside('ui/tsconfig.json', lambda s: s if '"paths"' in s else s.replace('"noEmit": true', '"noEmit": true,\n    "paths": { "@/*": ["./src/*"] }'))
ALIAS = '  resolve: { alias: { "@": fileURLToPath(new URL("./src", import.meta.url)) } },\n' 
HEAD = 'export default defineConfig({\n' 
outside('ui/vite.config.ts', lambda s: s if 'alias:' in s else s.replace(HEAD, HEAD + ALIAS, 1))
PATHS = re.compile(r'(?<![\w./-])((?:\.\./)*(?:ui/)?/?src/)([\w$./-]+\.(?:tsx?|css|json))(?![\w-])')
NAMED = ['ui/index.html', 'ui/package.json', 'ui/scripts/api-gen.ts', '.gitattributes', '.github/workflows/ci.yml', 'scripts/oxlint-rules/style-violations.ts', 'scripts/oxlint-rules/no-raw-api-paths.ts', 'crates/orx/src/store_import/legacy_upgrade.rs']
NAMED += [p for p in git('ls-files', '*.md').split('\n') if p]
for p in NAMED: outside(p, lambda s: PATHS.sub(lambda m: m.group(1) + new_of(m.group(2)), s))
git('add', '-A', 'ui', 'e2e', '--', *NAMED)
if unresolved: sys.exit('could not resolve: ' + ', '.join(f'{p}: {spec}' for p, spec in unresolved))
print('rewrote imports in', len(edits), 'files')
