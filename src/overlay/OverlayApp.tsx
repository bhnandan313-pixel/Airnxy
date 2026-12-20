import { useCallback, useEffect, useRef, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import type {
  AgentEvent,
  OverlayEvent,
  OverlayShape,
  VisionCalloutPayload,
} from '../types/skydive';
import { ModeIndicator } from '../components/ModeIndicator';
import { ArrowCallout } from './ArrowCallout';
import { clampCoordinate, normalizeTtlMs } from './bounds';
import { CircleHighlight } from './CircleHighlight';
import { GhostCursor } from './GhostCursor';

type AgentOverlayEvent = Extract<AgentEvent, { type: 'overlay' }>;

function toOverlayShape(command: AgentOverlayEvent): OverlayShape | null {
  switch (command.kind) {
    case 'arrow_note':
      return {
        kind: 'arrow_note',
        id: command.id,
        x: clampCoordinate(command.norm_x),
        y: clampCoordinate(command.norm_y),
        text: command.text,
        accent_color: command.color,
        text_color: '#f8fafc',
        bg_color: command.bg_color,
        animate_typewriter: true,
        ttl_ms: normalizeTtlMs(command.duration_sec),
      };
    case 'circle':
      return {
        kind: 'circle_highlight',
        id: command.id,
        x: clampCoordinate(command.norm_x),
        y: clampCoordinate(command.norm_y),
        radius_px: Math.max(22, Math.min(180, command.radius)),
        label: command.label,
        accent_color: command.color,
        text_color: '#f8fafc',
        bg_color: '#090d16',
        ttl_ms: normalizeTtlMs(8),
      };
    case 'ref_badge':
      return {
        kind: 'ref_badge',
        id: command.id,
        x: clampCoordinate(command.norm_x),
        y: clampCoordinate(command.norm_y),
        ref_id: command.ref_id,
        label: command.label,
        accent_color: command.color,
        ttl_ms: normalizeTtlMs(8),
      };
    case 'toast':
      return {
        kind: 'toast_banner',
        id: command.id,
        text: command.text,
        accent_color: command.color,
        text_color: '#f8fafc',
        bg_color: command.bg_color,
        ttl_ms: normalizeTtlMs(8),
      };
    case 'clear':
      return null;
  }
}

export function OverlayApp() {
  const [shapes, setShapes] = useState<OverlayShape[]>([]);
  const timersRef = useRef<Map<string, number>>(new Map());
  const [ghostCursor, setGhostCursor] = useState<{ x: number; y: number } | null>(
    null,
  );
  const [viewport, setViewport] = useState({
    w: window.innerWidth,
    h: window.innerHeight,
  });

  const clearAllTimers = useCallback(() => {
    timersRef.current.forEach((timerId) => window.clearTimeout(timerId));
    timersRef.current.clear();
  }, []);

  const removeShape = useCallback((id: string) => {
    const timerId = timersRef.current.get(id);
    if (timerId !== undefined) {
      window.clearTimeout(timerId);
      timersRef.current.delete(id);
    }
    setShapes((prev) => prev.filter((shape) => shape.id !== id));
  }, []);

  const addShape = useCallback(
    (shape: OverlayShape) => {
      const previousTimer = timersRef.current.get(shape.id);
      if (previousTimer !== undefined) {
        window.clearTimeout(previousTimer);
        timersRef.current.delete(shape.id);
      }

      const safeShape: OverlayShape = {
        ...shape,
        ...(shape.kind === 'arrow_note' ||
        shape.kind === 'circle_highlight' ||
        shape.kind === 'ref_badge'
          ? {
              x: clampCoordinate(shape.x),
              y: clampCoordinate(shape.y),
            }
          : {}),
        ttl_ms:
          shape.ttl_ms === null ? null : normalizeTtlMs(shape.ttl_ms / 1000),
      };
      setShapes((prev) => [
        ...prev.filter((existing) => existing.id !== safeShape.id),
        safeShape,
      ]);

      if (safeShape.ttl_ms !== null) {
        const timerId = window.setTimeout(
          () => removeShape(safeShape.id),
          safeShape.ttl_ms,
        );
        timersRef.current.set(safeShape.id, timerId);
      }
    },
    [removeShape],
  );

  useEffect(() => {
    const onResize = () =>
      setViewport({ w: window.innerWidth, h: window.innerHeight });
    window.addEventListener('resize', onResize);

    const clearShapes = () => {
      clearAllTimers();
      setShapes([]);
    };

    const unlistenPromise = listen<OverlayEvent>('skydive:overlay', (event) => {
      const payload = event.payload;
      if (payload.action === 'clear_all') {
        clearShapes();
        return;
      }

      addShape(payload.shape);
    });

    const agentUnlistenPromise = listen<AgentEvent>(
      'airnxy://agent-event',
      ({ payload }) => {
        if (payload.type === 'overlay') {
          if (payload.kind === 'clear') {
            clearShapes();
          } else {
            const shape = toOverlayShape(payload);
            if (shape) addShape(shape);
          }
        } else if (payload.type === 'ghost_cursor') {
          setGhostCursor({ x: payload.x, y: payload.y });
        }
      },
    );

    const cursorUnlistenPromise = listen<{ x: number; y: number }>(
      'airnxy://ghost-cursor',
      ({ payload }) => setGhostCursor(payload),
    );

    const visionUnlistenPromise = listen<VisionCalloutPayload>(
      'airnxy://vision-callout',
      ({ payload }) => {
        const shape: OverlayShape = {
          kind: 'arrow_note',
          id: `vision-${crypto.randomUUID()}`,
          x: payload.norm_x,
          y: payload.norm_y,
          text: `${payload.label} — ${payload.active_app}`,
          accent_color: '#22d3ee',
          text_color: '#f8fafc',
          bg_color: '#090d16',
          animate_typewriter: true,
          ttl_ms: 12000,
        };
        addShape(shape);
      },
    );

    return () => {
      window.removeEventListener('resize', onResize);
      clearAllTimers();
      unlistenPromise.then((fn) => fn());
      agentUnlistenPromise.then((fn) => fn());
      cursorUnlistenPromise.then((fn) => fn());
      visionUnlistenPromise.then((fn) => fn());
    };
  }, [addShape, clearAllTimers]);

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
        if (shape.kind === 'ref_badge') {
          return (
            <div
              key={shape.id}
              style={{
                left: `${(shape.x / 1000) * 100}%`,
                top: `${(shape.y / 1000) * 100}%`,
                borderColor: shape.accent_color,
                boxShadow: `0 10px 36px rgba(0,0,0,0.5), 0 0 22px ${shape.accent_color}80`,
              }}
              className="pointer-events-none fixed -translate-x-1/2 -translate-y-1/2 rounded-full border bg-slate-950/85 px-3 py-1.5 text-xs font-semibold text-slate-50 shadow-lg backdrop-blur-xl animate-skydive-pop"
            >
              <span style={{ color: shape.accent_color }}>
                [{shape.ref_id}]
              </span>{' '}
              {shape.label}
            </div>
          );
        }
        return (
          <div
            key={shape.id}
            style={{
              backgroundColor: `${shape.bg_color}eb`,
              color: shape.text_color,
              borderColor: `${shape.accent_color}bb`,
              boxShadow: `0 18px 48px rgba(0,0,0,0.55), 0 0 28px ${shape.accent_color}55`,
            }}
            className="pointer-events-none fixed bottom-10 left-1/2 -translate-x-1/2 rounded-full border px-6 py-3 text-sm font-medium shadow-2xl backdrop-blur-xl animate-skydive-pop"
          >
            {shape.text}
          </div>
        );
      })}
      <div className="fixed top-4 right-4 pointer-events-none">
        <ModeIndicator compact />
      </div>
      {ghostCursor && <GhostCursor x={ghostCursor.x} y={ghostCursor.y} />}
    </div>
  );
}
