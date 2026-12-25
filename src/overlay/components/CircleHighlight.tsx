import type { CircleHighlightShape } from '../../types/skydive';
import { clampCoordinate, clampRadiusPx } from '../bounds';

export function CircleHighlight({
  shape,
  screenW,
  screenH,
}: {
  shape: CircleHighlightShape;
  screenW: number;
  screenH: number;
}) {
  const nx = clampCoordinate(shape.norm_x);
  const ny = clampCoordinate(shape.norm_y);
  const cx = (nx / 1000) * screenW;
  const cy = (ny / 1000) * screenH;
  const r = clampRadiusPx(shape.radius_px);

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
          fill={`${shape.color}18`}
          stroke={shape.color}
          strokeWidth="3.5"
          strokeLinecap="round"
          className="animate-skydive-draw"
        />
      </svg>

      {shape.label && (
        <div
          style={{
            left: `${nx / 10}%`,
            top: `calc(${ny / 10}% + ${r + 14}px)`,
            transform: 'translateX(-50%)',
            borderColor: shape.color,
            boxShadow: `0 14px 40px rgba(0,0,0,0.5), 0 0 24px ${shape.color}55`,
          }}
          className="pointer-events-none fixed rounded-full border bg-slate-950/90 px-4 py-2 text-xs font-semibold text-slate-50 shadow-xl backdrop-blur-xl animate-skydive-pop"
        >
          {shape.label}
        </div>
      )}
    </>
  );
}
