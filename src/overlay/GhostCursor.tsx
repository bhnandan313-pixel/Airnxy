export function GhostCursor({ x, y }: { x: number; y: number }) {
  const scale = window.devicePixelRatio || 1;

  return (
    <div
      aria-hidden="true"
      className="pointer-events-none fixed z-[10000]"
      style={{ left: x / scale, top: y / scale }}
    >
      <span className="absolute -left-2 -top-2 h-7 w-7 rounded-full border border-cyan-300/70 animate-ping" />
      <svg
        width="24"
        height="30"
        viewBox="0 0 24 30"
        className="relative drop-shadow-[0_2px_4px_rgba(0,0,0,0.8)]"
      >
        <path
          d="M2 1L2 23L8 17L12 27L16 25L12 15L21 15Z"
          fill="#22d3ee"
          stroke="#f8fafc"
          strokeWidth="1.5"
          strokeLinejoin="round"
        />
      </svg>
    </div>
  );
}