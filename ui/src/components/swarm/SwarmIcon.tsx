const RING_DOTS: readonly [number, number, number][] = [
  [8, 3.1, 0],
  [12.24, 5.55, 0.25],
  [12.24, 10.45, 0.5],
  [8, 12.9, 0.75],
  [3.76, 10.45, 1.0],
  [3.76, 5.55, 1.25],
];

export function SwarmIcon({
  size = 14,
  live = false,
  className,
}: {
  size?: number;
  live?: boolean;
  className?: string;
}) {
  const pulse = live ? "motion-safe:animate-[or-experiment-pulse_2.4s_ease-in-out_infinite]" : undefined;
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      aria-hidden="true"
      className={className}
    >
      <circle cx="8" cy="8" r="1.55" fill="currentColor" />
      {RING_DOTS.map(([cx, cy, delay], index) => (
        <circle
          key={index}
          cx={cx}
          cy={cy}
          r="1.3"
          fill="currentColor"
          opacity={index % 2 === 0 ? 0.9 : 0.65}
          className={pulse}
          style={live ? { animationDelay: `${delay}s` } : undefined}
        />
      ))}
    </svg>
  );
}
