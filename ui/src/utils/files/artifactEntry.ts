import type { ArtifactEntry } from "@/api/api.gen";

export function findArtifactEntry(entries: ArtifactEntry[], path: string): ArtifactEntry | null {
  for (const e of entries) {
    if (e.path === path) return e;
    if (e.isDir && path.startsWith(`${e.path}/`)) {
      const hit = findArtifactEntry(e.children ?? [], path);
      if (hit) return hit;
    }
  }
  return null;
}
