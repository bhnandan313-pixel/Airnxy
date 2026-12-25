import { clampCoordinate } from '../bounds';

export function GhostCursor({
  x,
  y,
  normX,
  normY,
}: {
  x: number;
  y: number;
  normX?: number | null;
  normY?: number | null;
}) {
  const scale = window.devicePixelRatio || 1;
  const style =
    typeof normX === 'number' && typeof normY === 'number'
      ? {
          left: `${clampCoordinate(normX) / 10}%`,
          top: `${clampCoordinate(normY) / 10}%`,
        }
      : {
          left: `${x / scale}px`,
          top: `${y / scale}px`,
        };

  return (
    <div
      aria-hidden="true"
      className="pointer-events-none fixed z-[10000]"
      style={style}
    >
      <span className="absolute -left-2 -top-2 h-7 w-7 animate-ping rounded-full border border-cyan-300/70" />
      <svg
        width="24"
        height="30"
        viewBox="0 0 24 30"
        className="relative drop-shadow-[0_0_10px_rgba(34,211,238,0.75)] drop-shadow-[0_2px_4px_rgba(0,0,0,0.8)]"
      >
        <defs>
          <linearGradient id="skydive-ghost-cursor" x1="0" y1="0" x2="1" y2="1">
            <stop offset="0%" stopColor="#67e8f9" />
            <stop offset="55%" stopColor="#22d3ee" />
            <stop offset="100%" stopColor="#a78bfa" />
          </linearGradient>
        </defs>
        <path
          d="M2 1L2 23L8 17L12 27L16 25L12 15L21 15Z"
          fill="url(#skydive-ghost-cursor)"
          stroke="#f8fafc"
          strokeWidth="1.5"
          strokeLinejoin="round"
        />
      </svg>
    </div>
  );
}
