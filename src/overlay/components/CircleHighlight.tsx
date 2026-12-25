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

  const glowId = `circle-glow-${shape.id}`;

  return (
    <>
      <svg
        width={screenW}
        height={screenH}
        className="pointer-events-none fixed inset-0 overflow-visible"
      >
        <defs>
          <filter id={glowId}>
            <feDropShadow
              dx="0"
              dy="0"
              stdDeviation="4.5"
              floodColor={shape.color}
              floodOpacity="0.7"
            />
          </filter>
        </defs>
        <circle
          cx={cx}
          cy={cy}
          r={r + 6}
          fill="none"
          stroke={shape.color}
          strokeOpacity="0.35"
          strokeWidth="1.5"
          className="animate-skydive-pulse"
        />
        <path
          d={d}
          pathLength={1}
          fill={`${shape.color}1c`}
          stroke={shape.color}
          strokeWidth="3.5"
          strokeLinecap="round"
          filter={`url(#${glowId})`}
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
            boxShadow: `0 14px 40px rgba(0,0,0,0.6), 0 0 26px ${shape.color}66`,
          }}
          className="pointer-events-none fixed flex items-center gap-2 rounded-full border bg-slate-950/92 px-3.5 py-1.5 text-xs font-semibold text-slate-50 shadow-xl backdrop-blur-xl animate-skydive-pop"
        >
          <span
            style={{
              backgroundColor: shape.color,
              boxShadow: `0 0 8px ${shape.color}`,
            }}
            className="h-2 w-2 shrink-0 rounded-full"
          />
          <span>{shape.label}</span>
        </div>
      )}
    </>
  );
}
