import { createFileRoute } from "@tanstack/react-router";
import { ReproducePage } from "@/components/projects/ReproducePage";

const PAPER_ID = /^[\w.-]+(\/[\w.-]+)?$/;

export function linkedPaperId(splat: string | undefined): string | null {
  return splat && splat.length <= 128 && PAPER_ID.test(splat) ? splat : null;
}

// The id rides in the path: the router would read `?id=2401.10000` as the number 2401.1.
export const Route = createFileRoute("/reproduce/$")({
  component: function Reproduce() {
    const { _splat: splat } = Route.useParams();
    return <ReproducePage paperId={linkedPaperId(splat)} />;
  },
});
