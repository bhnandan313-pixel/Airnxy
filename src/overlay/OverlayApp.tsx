import { useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import type { OverlayEvent, OverlayShape } from '../types/skydive';
import { ArrowCallout } from './ArrowCallout';
import { CircleHighlight } from './CircleHighlight';

export function OverlayApp() {
  const [shapes, setShapes] = useState<OverlayShape[]>([]);
  const [viewport, setViewport] = useState({
    w: window.innerWidth,
    h: window.innerHeight,
  });

  useEffect(() => {
    const onResize = () =>
      setViewport({ w: window.innerWidth, h: window.innerHeight });
    window.addEventListener('resize', onResize);

    const timers = new Map<string, number>();

    const unlistenPromise = listen<OverlayEvent>('skydive:overlay', (event) => {
      const payload = event.payload;
      if (payload.action === 'clear_all') {
        timers.forEach((t) => window.clearTimeout(t));
        timers.clear();
        setShapes([]);
        return;
      }

      const shape = payload.shape;
      setShapes((prev) => [...prev.filter((s) => s.id !== shape.id), shape]);

      if (shape.ttl_ms !== null) {
        const timerId = window.setTimeout(() => {
          setShapes((prev) => prev.filter((s) => s.id !== shape.id));
          timers.delete(shape.id);
        }, shape.ttl_ms);
        timers.set(shape.id, timerId);
      }
    });

    return () => {
      window.removeEventListener('resize', onResize);
      timers.forEach((t) => window.clearTimeout(t));
      unlistenPromise.then((fn) => fn());
    };
  }, []);

  return (
    <div className="pointer-events-none fixed inset-0 bg-transparent select-none">
      {shapes.map((shape) => {
        if (shape.kind === 'arrow_note') {
          return (
            <ArrowCallout
              key={shape.id}
              shape={shape}
              screenW={viewport.w}
              screenH={viewport.h}
            />
          );
        }
        if (shape.kind === 'circle_highlight') {
          return (
            <CircleHighlight
              key={shape.id}
              shape={shape}
              screenW={viewport.w}
              screenH={viewport.h}
            />
          );
        }
        return (
          <div
            key={shape.id}
            style={{
              backgroundColor: `${shape.bg_color}eb`,
              color: shape.text_color,
              borderColor: `${shape.accent_color}bb`,
            }}
            className="pointer-events-none fixed bottom-10 left-1/2 -translate-x-1/2 rounded-full border px-5 py-2 text-sm font-medium shadow-2xl backdrop-blur-md animate-skydive-pop"
          >
            {shape.text}
          </div>
        );
      })}
    </div>
  );
}
