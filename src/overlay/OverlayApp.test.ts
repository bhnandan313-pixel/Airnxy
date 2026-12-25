import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';
import { OverlayApp, resolveOverlayAccentColor, sanitizeOverlayShape } from './OverlayApp';
import { DEFAULT_TTL_MS, MAX_TTL_MS, MIN_RADIUS_PX, MIN_TTL_MS } from './bounds';

describe('OverlayApp shape sanitization', () => {
  it('clamps out-of-range and non-finite coordinates on arrow and ref badges', () => {
    const arrow = sanitizeOverlayShape({
      kind: 'arrow_note',
      id: 'a1',
      norm_x: Number.NaN,
      norm_y: 1450,
      text: 'Click here',
      color: '#22d3ee',
      bg_color: '#090d16',
      ttl_ms: -5,
    });
    expect(arrow.kind).toBe('arrow_note');
    if (arrow.kind === 'arrow_note') {
      expect(arrow.norm_x).toBe(0);
      expect(arrow.norm_y).toBe(1000);
      expect(arrow.ttl_ms).toBe(DEFAULT_TTL_MS);
    }

    const badge = sanitizeOverlayShape({
      kind: 'ref_badge',
      id: 'b1',
      norm_x: -100,
      norm_y: Number.POSITIVE_INFINITY,
      ref_id: '@e4',
      label: 'Submit',
      color: '#38bdf8',
      ttl_ms: 999_999,
    });
    if (badge.kind === 'ref_badge') {
      expect(badge.norm_x).toBe(0);
      expect(badge.norm_y).toBe(0);
      expect(badge.ttl_ms).toBe(MAX_TTL_MS);
    }
  });

  it('clamps circle radius and short TTLs into safe bounds', () => {
    const circle = sanitizeOverlayShape({
      kind: 'circle_highlight',
      id: 'c1',
      norm_x: 500,
      norm_y: 500,
      radius_px: 2,
      label: 'Approve?',
      color: '#f59e0b',
      ttl_ms: 100,
    });
    if (circle.kind === 'circle_highlight') {
      expect(circle.radius_px).toBe(MIN_RADIUS_PX);
      expect(circle.ttl_ms).toBe(MIN_TTL_MS);
    }
  });

  it('resolves accent presets for default callouts while keeping custom colors', () => {
    expect(resolveOverlayAccentColor('#22d3ee', 'emerald')).toBe('#34d399');
    expect(resolveOverlayAccentColor('#22d3ee', 'slate')).toBe('#94a3b8');
    expect(resolveOverlayAccentColor('#f59e0b', 'emerald')).toBe('#f59e0b');
  });
});

describe('OverlayApp SSR rendering', () => {
  it('renders Teach/Point arrow notes, circle highlights, ref badges, and ghost cursor', () => {
    const html = renderToStaticMarkup(
      createElement(OverlayApp, {
        initialAccentPreset: 'emerald',
        initialGhostCursor: { x: 400, y: 300, norm_x: 420, norm_y: 350 },
        initialShapes: [
          {
            kind: 'arrow_note',
            id: 'teach-1',
            norm_x: 300,
            norm_y: 400,
            text: 'Click Compose to start a draft',
            color: '#22d3ee',
            bg_color: 'rgba(9, 13, 22, 0.92)',
            ttl_ms: 10000,
          },
          {
            kind: 'circle_highlight',
            id: 'teach-2',
            norm_x: 650,
            norm_y: 250,
            radius_px: 48,
            label: 'Settings gear',
            color: '#22d3ee',
            ttl_ms: 10000,
          },
          {
            kind: 'ref_badge',
            id: 'ref-1',
            norm_x: 500,
            norm_y: 500,
            ref_id: 'e12',
            label: 'Send',
            color: '#f59e0b',
            ttl_ms: 8000,
          },
        ],
      }),
    );

    expect(html).toContain('Skydive · Teach');
    expect(html).toContain('Click Compose to start a draft');
    expect(html).toContain('Settings gear');
    expect(html).toContain('[@e12]');
    expect(html).toContain('#34d399');
  });

  it('hides vision corner waves by default when visionScanning is inactive', () => {
    const html = renderToStaticMarkup(createElement(OverlayApp));
    expect(html).not.toContain('data-testid="vision-corner-waves"');
  });

  it('renders all four animated corner waves when visionScanning is active', () => {
    const html = renderToStaticMarkup(
      createElement(OverlayApp, {
        initialVisionScanning: true,
        initialVisionLabel: "Locating 'Play' on screen...",
        initialAccentPreset: 'emerald',
      }),
    );

    expect(html).toContain('data-testid="vision-corner-waves"');
    expect(html).toContain('data-corner="top-left"');
    expect(html).toContain('data-corner="top-right"');
    expect(html).toContain('data-corner="bottom-left"');
    expect(html).toContain('data-corner="bottom-right"');
    expect(html).toContain("Locating &#x27;Play&#x27; on screen...");
    expect(html).toContain('#34d399');
  });
});
