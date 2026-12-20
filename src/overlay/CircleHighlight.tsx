import type { OverlayShape } from '../types/skydive';

type CircleShape = Extract<OverlayShape, { kind: 'circle_highlight' }>;

export function CircleHighlight({
  shape,
  screenW,
  screenH,
}: {
  shape: CircleShape;
  screenW: number;
  screenH: number;
}) {
  const cx = (shape.x / 1000) * screenW;
  const cy = (shape.y / 1000) * screenH;
  const r = shape.radius_px;

  // Slightly organic hand-drawn SVG circle path
  const d = `M ${cx} ${cy - r}
             C ${cx + r * 0.6} ${cy - r * 1.04}, ${cx + r * 1.04} ${cy - r * 0.55}, ${cx + r} ${cy}
             C ${cx + r * 1.02} ${cy + r * 0.62}, ${cx + r * 0.55} ${cy + r * 1.03}, ${cx} ${cy + r}
             C ${cx - r * 0.6} ${cy + r * 1.02}, ${cx - r * 1.05} ${cy + r * 0.52}, ${cx - r} ${cy}
             C ${cx - r * 1.02} ${cy - r * 0.58}, ${cx - r * 0.5} ${cy - r * 1.02}, ${cx + 4} ${cy - r + 2}`;

  return (
    <>
      <svg
        width={screenW}
        height={screenH}
        className="pointer-events-none fixed inset-0 overflow-visible"
      >
        <path
          d={d}
          pathLength={1}
          fill={`${shape.accent_color}18`}
          stroke={shape.accent_color}
          strokeWidth="3.5"
          strokeLinecap="round"
          className="animate-skydive-draw"
        />
      </svg>

      {shape.label && (
        <div
          style={{
            left: cx,
            top: cy + r + 14,
            transform: 'translateX(-50%)',
            backgroundColor: `${shape.bg_color}eb`,
            color: shape.text_color,
            borderColor: `${shape.accent_color}cc`,
            boxShadow: `0 14px 40px rgba(0,0,0,0.5), 0 0 24px ${shape.accent_color}55`,
          }}
          className="pointer-events-none fixed rounded-full border px-4 py-2 text-xs font-semibold shadow-xl backdrop-blur-xl animate-skydive-pop"
        >
          {shape.label}
        </div>
      )}
    </>
  );
}
