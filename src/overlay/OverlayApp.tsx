import { useCallback, useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { ModeIndicator } from '../hud/components/ModeIndicator';
import { ACCENT_PRESETS } from '../hud/hudState';
import type {
  AccentPreset,
  AgentEvent,
  AppSettings,
  GhostCursorPos,
  OverlayEvent,
  OverlayShape,
  VisionCalloutPayload,
  VisionScanningPayload,
} from '../types/skydive';
import { clampCoordinate, clampRadiusPx, normalizeTtlMs } from './bounds';
import { ArrowCallout } from './components/ArrowCallout';
import { CircleHighlight } from './components/CircleHighlight';
import { GhostCursor } from './components/GhostCursor';
import { VisionCornerWaves } from './components/VisionCornerWaves';

export function sanitizeOverlayShape(shape: OverlayShape): OverlayShape {
  const ttl_ms = normalizeTtlMs(shape.ttl_ms);
  switch (shape.kind) {
    case 'arrow_note':
      return {
        ...shape,
        norm_x: clampCoordinate(shape.norm_x),
        norm_y: clampCoordinate(shape.norm_y),
        ttl_ms,
      };
    case 'circle_highlight':
      return {
        ...shape,
        norm_x: clampCoordinate(shape.norm_x),
        norm_y: clampCoordinate(shape.norm_y),
        radius_px: clampRadiusPx(shape.radius_px),
        ttl_ms,
      };
    case 'ref_badge':
      return {
        ...shape,
        norm_x: clampCoordinate(shape.norm_x),
        norm_y: clampCoordinate(shape.norm_y),
        ttl_ms,
      };
    case 'toast_banner':
      return {
        ...shape,
        ttl_ms,
      };
  }
}

export function resolveOverlayAccentColor(
  shapeColor: string,
  preset: AccentPreset,
): string {
  const presetHex = ACCENT_PRESETS[preset]?.hex ?? ACCENT_PRESETS.cyan.hex;
  // Preserve explicit non-default colors (e.g., amber/rose safety callouts);
  // map the default cyan accent to the active AppearanceSettings preset.
  if (!shapeColor || shapeColor.toLowerCase() === '#22d3ee') {
    return presetHex;
  }
  return shapeColor;
}

export interface OverlayAppProps {
  initialShapes?: OverlayShape[];
  initialGhostCursor?: GhostCursorPos | null;
  initialAccentPreset?: AccentPreset;
  initialVisionScanning?: boolean;
  initialVisionLabel?: string | null;
}

const VISION_SCAN_SAFETY_TIMEOUT_MS = 30_000;

export function OverlayApp({
  initialShapes = [],
  initialGhostCursor = null,
  initialAccentPreset = 'cyan',
  initialVisionScanning = false,
  initialVisionLabel = null,
}: OverlayAppProps) {
  const [shapes, setShapes] = useState<OverlayShape[]>(() =>
    initialShapes.map(sanitizeOverlayShape),
  );
  const timersRef = useRef<Map<string, number>>(new Map());
  const visionTimeoutRef = useRef<number | null>(null);
  const [visionScanning, setVisionScanning] = useState<boolean>(
    initialVisionScanning,
  );
  const [visionLabel, setVisionLabel] = useState<string | null>(
    initialVisionLabel,
  );
  const [ghostCursor, setGhostCursor] = useState<GhostCursorPos | null>(
    initialGhostCursor,
  );
  const [accentPreset, setAccentPreset] =
    useState<AccentPreset>(initialAccentPreset);
  const accentPresetRef = useRef<AccentPreset>(initialAccentPreset);
  accentPresetRef.current = accentPreset;

  const [viewport, setViewport] = useState(() =>
    typeof window !== 'undefined'
      ? { w: window.innerWidth, h: window.innerHeight }
      : { w: 1920, h: 1080 },
  );

  const clearAllTimers = useCallback(() => {
    if (typeof window === 'undefined') return;
    timersRef.current.forEach((timerId) => window.clearTimeout(timerId));
    timersRef.current.clear();
  }, []);

  const clearVisionTimer = useCallback(() => {
    if (typeof window === 'undefined') return;
    if (visionTimeoutRef.current !== null) {
      window.clearTimeout(visionTimeoutRef.current);
      visionTimeoutRef.current = null;
    }
  }, []);

  const updateVisionScanning = useCallback(
    (active: boolean, label?: string | null) => {
      clearVisionTimer();
      setVisionScanning(active);
      setVisionLabel(active ? (label ?? null) : null);
      if (active && typeof window !== 'undefined') {
        visionTimeoutRef.current = window.setTimeout(() => {
          visionTimeoutRef.current = null;
          setVisionScanning(false);
          setVisionLabel(null);
        }, VISION_SCAN_SAFETY_TIMEOUT_MS);
      }
    },
    [clearVisionTimer],
  );

  const removeShape = useCallback((id: string) => {
    if (typeof window !== 'undefined') {
      const timerId = timersRef.current.get(id);
      if (timerId !== undefined) {
        window.clearTimeout(timerId);
        timersRef.current.delete(id);
      }
    }
    setShapes((prev) => prev.filter((s) => s.id !== id));
  }, []);

  const addShape = useCallback(
    (rawShape: OverlayShape) => {
      if (typeof window !== 'undefined') {
        const prevTimer = timersRef.current.get(rawShape.id);
        if (prevTimer !== undefined) {
          window.clearTimeout(prevTimer);
          timersRef.current.delete(rawShape.id);
        }
      }

      const safe = sanitizeOverlayShape(rawShape);
      setShapes((prev) => [...prev.filter((s) => s.id !== safe.id), safe]);

      if (typeof window !== 'undefined') {
        const timerId = window.setTimeout(() => {
          removeShape(safe.id);
        }, safe.ttl_ms);
        timersRef.current.set(safe.id, timerId);
      }
    },
    [removeShape],
  );

  useEffect(() => {
    const onResize = () =>
      setViewport({ w: window.innerWidth, h: window.innerHeight });
    window.addEventListener('resize', onResize);

    void invoke<AppSettings>('get_app_settings')
      .then((settings) => {
        setAccentPreset(settings.appearance.accent_preset);
      })
      .catch(() => {});

    const settingsUnlisten = listen<AppSettings>(
      'airnxy://settings-updated',
      ({ payload }) => {
        setAccentPreset(payload.appearance.accent_preset);
      },
    );

    const handleOverlayEvent = (payload: OverlayEvent) => {
      if (payload.action === 'clear') {
        clearAllTimers();
        setShapes([]);
      } else if (payload.action === 'remove') {
        removeShape(payload.id);
      } else if (payload.action === 'add') {
        addShape(payload.shape);
      }
    };

    const overlayUnlisten = listen<OverlayEvent>(
      'airnxy://overlay-event',
      ({ payload }) => handleOverlayEvent(payload),
    );

    const legacyOverlayUnlisten = listen<OverlayEvent>(
      'skydive:overlay',
      ({ payload }) => handleOverlayEvent(payload),
    );

    const agentUnlisten = listen<AgentEvent>(
      'airnxy://agent-event',
      ({ payload }) => {
        if (payload.type === 'ghost_cursor') {
          setGhostCursor({
            x: payload.x,
            y: payload.y,
            norm_x: payload.norm_x,
            norm_y: payload.norm_y,
          });
        } else if (payload.type === 'status') {
          if (payload.stage === 'vision') {
            updateVisionScanning(true, payload.message);
          } else {
            updateVisionScanning(false, null);
          }
        } else if (
          payload.type === 'route_changed' ||
          payload.type === 'error' ||
          payload.type === 'paused'
        ) {
          updateVisionScanning(false, null);
        } else if (payload.type === 'done' || payload.type === 'aborted') {
          setGhostCursor(null);
          updateVisionScanning(false, null);
        }
      },
    );

    const visionScanningUnlisten = listen<VisionScanningPayload>(
      'airnxy://vision-scanning',
      ({ payload }) => {
        updateVisionScanning(payload.active, payload.label ?? null);
      },
    );

    const killswitchUnlisten = listen('airnxy://killswitch', () => {
      updateVisionScanning(false, null);
    });

    const cursorUnlisten = listen<GhostCursorPos>(
      'airnxy://ghost-cursor',
      ({ payload }) => setGhostCursor(payload),
    );

    const visionUnlisten = listen<VisionCalloutPayload>(
      'airnxy://vision-callout',
      ({ payload }) => {
        const accentHex =
          ACCENT_PRESETS[accentPresetRef.current]?.hex ??
          ACCENT_PRESETS.cyan.hex;
        addShape({
          kind: 'arrow_note',
          id: `vision-${crypto.randomUUID()}`,
          norm_x: payload.norm_x,
          norm_y: payload.norm_y,
          text: `${payload.label} — ${payload.active_app}`,
          color: accentHex,
          bg_color: 'rgba(9, 13, 22, 0.92)',
          ttl_ms: 12000,
        });
      },
    );

    return () => {
      window.removeEventListener('resize', onResize);
      clearAllTimers();
      clearVisionTimer();
      void settingsUnlisten.then((fn) => fn());
      void overlayUnlisten.then((fn) => fn());
      void legacyOverlayUnlisten.then((fn) => fn());
      void agentUnlisten.then((fn) => fn());
      void visionScanningUnlisten.then((fn) => fn());
      void killswitchUnlisten.then((fn) => fn());
      void cursorUnlisten.then((fn) => fn());
      void visionUnlisten.then((fn) => fn());
    };
  }, [
    addShape,
    clearAllTimers,
    clearVisionTimer,
    removeShape,
    updateVisionScanning,
  ]);

  const activeAccentHex =
    ACCENT_PRESETS[accentPreset]?.hex ?? ACCENT_PRESETS.cyan.hex;

  return (
    <div className="pointer-events-none fixed inset-0 bg-transparent select-none">
      <VisionCornerWaves
        active={visionScanning}
        accentColor={activeAccentHex}
        label={visionLabel}
      />

      {shapes.map((rawShape) => {
        const color = resolveOverlayAccentColor(rawShape.color, accentPreset);
        const shape = { ...rawShape, color };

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
          const nx = clampCoordinate(shape.norm_x);
          const ny = clampCoordinate(shape.norm_y);
          return (
            <div
              key={shape.id}
              style={{
                left: `${nx / 10}%`,
                top: `${ny / 10}%`,
                borderColor: shape.color,
                boxShadow: `0 10px 36px rgba(0,0,0,0.5), 0 0 22px ${shape.color}80`,
              }}
              className="pointer-events-none fixed -translate-x-1/2 -translate-y-1/2 rounded-full border bg-slate-950/90 px-3 py-1.5 text-xs font-semibold text-slate-50 shadow-lg backdrop-blur-xl animate-skydive-pop"
            >
              <span style={{ color: shape.color }}>
                [@{shape.ref_id.replace(/^@/, '')}]
              </span>{' '}
              {shape.label}
            </div>
          );
        }
        return (
          <div
            key={shape.id}
            style={{
              backgroundColor: shape.bg_color,
              color: shape.color,
              borderColor: `${shape.color}88`,
              boxShadow: `0 18px 48px rgba(0,0,0,0.55), 0 0 28px ${shape.color}40`,
            }}
            className="pointer-events-none fixed bottom-10 left-1/2 -translate-x-1/2 rounded-full border px-6 py-3 text-sm font-medium shadow-2xl backdrop-blur-xl animate-skydive-pop"
          >
            {shape.text}
          </div>
        );
      })}

      <div className="pointer-events-none fixed top-4 right-4">
        <ModeIndicator compact />
      </div>

      {ghostCursor && (
        <GhostCursor
          x={ghostCursor.x}
          y={ghostCursor.y}
          normX={ghostCursor.norm_x}
          normY={ghostCursor.norm_y}
          accentColor={activeAccentHex}
        />
      )}
    </div>
  );
}
