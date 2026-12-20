import { useEffect, useState } from 'react';
import type { OverlayShape } from '../types/skydive';

type ArrowNoteShape = Extract<OverlayShape, { kind: 'arrow_note' }>;

function Typewriter({ text, enabled }: { text: string; enabled: boolean }) {
  const [visible, setVisible] = useState(enabled ? '' : text);

  useEffect(() => {
    if (!enabled) {
      setVisible(text);
      return;
    }
    let i = 0;
    setVisible('');
    const id = window.setInterval(() => {
      i += 1;
      setVisible(text.slice(0, i));
      if (i >= text.length) window.clearInterval(id);
    }, 22);
    return () => window.clearInterval(id);
  }, [text, enabled]);

  return (
    <span>
      {visible}
      {visible.length < text.length && (
        <span className="ml-0.5 inline-block h-3.5 w-1.5 animate-pulse bg-current align-middle" />
      )}
    </span>
  );
}

export function ArrowCallout({
  shape,
  screenW,
  screenH,
}: {
  shape: ArrowNoteShape;
  screenW: number;
  screenH: number;
}) {
  const tipX = (shape.x / 1000) * screenW;
  const tipY = (shape.y / 1000) * screenH;

  // Automatically angle the text bubble away from screen edges
  const placeLeft = shape.x > 580;
  const placeBelow = shape.y < 240;

  const boxX = Math.max(40, Math.min(screenW - 40, tipX + (placeLeft ? -165 : 155)));
  const boxY = Math.max(95, Math.min(screenH - 60, tipY + (placeBelow ? 115 : -105)));

  // Smooth curved quadratic bezier arrow (feels hand-drawn like Skydive)
  const ctrlX = (boxX + tipX) * 0.5 + (placeLeft ? 28 : -28);
  const ctrlY = boxY;
  const pathD = `M ${boxX} ${boxY} Q ${ctrlX} ${ctrlY} ${tipX} ${tipY}`;
  const markerId = `skydive-arrowhead-${shape.id}`;

  return (
    <>
      <svg
        width={screenW}
        height={screenH}
        className="pointer-events-none fixed inset-0 overflow-visible"
      >
        <defs>
          <marker
            id={markerId}
            markerWidth="10"
            markerHeight="10"
            refX="7"
            refY="5"
            orient="auto"
          >
            <path d="M0,1 L9,5 L0,9 L2.5,5 Z" fill={shape.accent_color} />
          </marker>
          <filter id={`glow-${shape.id}`}>
            <feDropShadow
              dx="0"
              dy="2"
              stdDeviation="3"
              floodColor={shape.accent_color}
              floodOpacity="0.55"
            />
          </filter>
        </defs>

        {/* Pulsing pointer target ring */}
        <circle
          cx={tipX}
          cy={tipY}
          r="12"
          fill="none"
          stroke={shape.accent_color}
          strokeWidth="2"
          className="animate-skydive-pulse"
        />
        <circle cx={tipX} cy={tipY} r="3.5" fill={shape.accent_color} />

        {/* Animated curved arrow */}
        <path
          d={pathD}
          pathLength={1}
          fill="none"
          stroke={shape.accent_color}
          strokeWidth="3"
          strokeLinecap="round"
          markerEnd={`url(#${markerId})`}
          filter={`url(#glow-${shape.id})`}
          className="animate-skydive-draw"
        />
      </svg>

      {/* Live-typed Skydive note card */}
      <div
        style={{
          left: boxX,
          top: boxY,
          transform: placeLeft ? 'translate(-100%, -50%)' : 'translate(0%, -50%)',
          backgroundColor: `${shape.bg_color}eb`,
          color: shape.text_color,
          borderColor: `${shape.accent_color}cc`,
          boxShadow: `0 18px 48px rgba(0,0,0,0.55), 0 0 30px ${shape.accent_color}4d`,
        }}
        className="pointer-events-none fixed max-w-[290px] rounded-2xl border-2 px-4 py-3 text-[13px] font-medium leading-snug shadow-2xl backdrop-blur-xl animate-skydive-pop"
      >
        <div
          style={{ color: shape.accent_color }}
          className="mb-1 flex items-center gap-1.5 text-[10px] font-extrabold uppercase tracking-[0.22em]"
        >
          <span
            className="h-1.5 w-1.5 rounded-full"
            style={{
              backgroundColor: shape.accent_color,
              boxShadow: `0 0 8px ${shape.accent_color}`,
            }}
          />
          Skydive
        </div>
        <Typewriter text={shape.text} enabled={shape.animate_typewriter} />
      </div>
    </>
  );
}
