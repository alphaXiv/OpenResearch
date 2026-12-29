import { cn } from "@/components/ui/cn";

export type SwarmShape = "diamond" | "triangle" | "hexagon" | "circle" | "square" | "pentagon";

export function AgentShapeMark({
  shape,
  size = 13,
  className,
}: {
  shape: SwarmShape;
  size?: number;
  className?: string;
}) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      aria-hidden="true"
      className={cn("shrink-0", className)}
    >
      {shape === "diamond" && (
        <path d="M8 1.75L14.25 8L8 14.25L1.75 8Z" fill="currentColor" fillOpacity="0.18" stroke="currentColor" strokeWidth="1.5" strokeLinejoin="round" />
      )}
      {shape === "triangle" && (
        <path d="M8 2.25L14 13.25H2L8 2.25Z" fill="currentColor" fillOpacity="0.18" stroke="currentColor" strokeWidth="1.5" strokeLinejoin="round" />
      )}
      {shape === "hexagon" && (
        <path d="M8 1.75L13.5 4.85V11.15L8 14.25L2.5 11.15V4.85L8 1.75Z" fill="currentColor" fillOpacity="0.18" stroke="currentColor" strokeWidth="1.5" strokeLinejoin="round" />
      )}
      {shape === "circle" && (
        <circle cx="8" cy="8" r="5.75" fill="currentColor" fillOpacity="0.18" stroke="currentColor" strokeWidth="1.5" />
      )}
      {shape === "square" && (
        <rect x="2.5" y="2.5" width="11" height="11" rx="2.25" fill="currentColor" fillOpacity="0.18" stroke="currentColor" strokeWidth="1.5" />
      )}
      {shape === "pentagon" && (
        <path d="M8 1.85L14 6.2L11.7 13.4H4.3L2 6.2L8 1.85Z" fill="currentColor" fillOpacity="0.18" stroke="currentColor" strokeWidth="1.5" strokeLinejoin="round" />
      )}
    </svg>
  );
}
