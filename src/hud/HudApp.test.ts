import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';
import type { ProvidersSnapshot } from '../types/skydive';
import {
  computeHudWindowHeight,
  createInitialHudState,
  DEFAULT_APP_SETTINGS,
  HudApp,
  hudReducer,
  selectPrimaryProvider,
} from './HudApp';
import { ProvidersPanel } from './components/ProvidersPanel';

const SAMPLE_SNAPSHOT: ProvidersSnapshot = {
  allow_paid_fallback: false,
  auto_failover: true,
  request_timeout_secs: 12,
  max_retries: 1,
  providers: [
    {
      id: 'openrouter',
      label: 'OpenRouter',
      enabled: true,
      priority: 1,
      selected_model: 'openrouter/free',
      vision_model: 'qwen/qwen2.5-vl-72b-instruct:free',
      base_url: 'https://openrouter.ai/api/v1',
      has_secret: true,
      connected: true,
    },
    {
      id: 'colab_tunnel',
      label: 'Colab Tunnel',
      enabled: true,
      priority: 0,
      selected_model: 'qwen4-35b',
      vision_model: 'qwen4-35b',
      base_url: 'https://demo.trycloudflare.com/v1',
      has_secret: true,
      connected: true,
    },
  ],
};

describe('HudApp reducer and state transitions', () => {
  it('transitions across all 5 HUD states cleanly', () => {
    let state = createInitialHudState();
    expect(state.status).toBe('idle');

    // Idle -> Listening
    state = hudReducer(state, {
      type: 'voice_listening_changed',
      listening: true,
    });
    expect(state.status).toBe('listening');

    // Listening -> Thinking
    state = hudReducer(state, {
      type: 'agent_event',
      event: {
        type: 'status',
        stage: 'thinking',
        message: 'Planning step 1…',
        provider: 'colab_tunnel',
        model: 'qwen4-35b',
      },
    });
    expect(state.status).toBe('thinking');

    // Thinking -> Acting
    state = hudReducer(state, {
      type: 'agent_event',
      event: {
        type: 'status',
        stage: 'acting',
        message: 'Clicking Save button',
        provider: 'colab_tunnel',
        model: 'qwen4-35b',
      },
    });
    expect(state.status).toBe('acting');

    // Acting -> Paused
    state = hudReducer(state, {
      type: 'agent_paused_event',
      payload: {
        reason: 'user_mouse_override',
        message: 'Paused because user moved the mouse.',
      },
    });
    expect(state.status).toBe('paused');
    expect(state.pausePayload?.reason).toBe('user_mouse_override');

    // Paused -> Resumed -> Done (Idle)
    state = hudReducer(state, {
      type: 'agent_event',
      event: { type: 'resumed' },
    });
    expect(state.status).toBe('thinking');
    expect(state.pausePayload).toBeNull();

    state = hudReducer(state, {
      type: 'agent_event',
      event: { type: 'done' },
    });
    expect(state.status).toBe('idle');
  });

  it('updates provider badge on snapshot, primary success, and failover events', () => {
    let state = createInitialHudState();

    // Initialize from snapshot (priority 0 connected provider = colab_tunnel)
    const primary = selectPrimaryProvider(SAMPLE_SNAPSHOT);
    expect(primary?.provider).toBe('colab_tunnel');
    state = hudReducer(state, {
      type: 'providers_snapshot_loaded',
      snapshot: SAMPLE_SNAPSHOT,
    });
    expect(state.activeProvider).toEqual({
      provider: 'colab_tunnel',
      label: 'Colab',
      model: 'qwen4-35b',
      failoverActive: false,
    });

    // Failover via airnxy://failover
    state = hudReducer(state, {
      type: 'failover_event',
      payload: {
        from_provider: 'colab_tunnel',
        to_provider: 'openrouter',
        model_used: 'openrouter/free',
        reason: 'timeout after 12s',
        latency_ms: 12004,
      },
    });
    expect(state.activeProvider?.provider).toBe('openrouter');
    expect(state.activeProvider?.model).toBe('openrouter/free');
    expect(state.activeProvider?.failoverActive).toBe(true);
    expect(state.failoverToast?.toProvider).toBe('openrouter');

    // Primary success via step_completed updates badge and clears failoverActive
    state = hudReducer(state, {
      type: 'agent_event',
      event: {
        type: 'step_completed',
        step: {
          step_index: 1,
          tool_name: 'click',
          summary: 'Clicked Compose',
          provider: 'gemini',
          model: 'gemini-2.5-flash',
          latency_ms: 340,
          ok: true,
          timestamp_ms: 1000,
        },
      },
    });
    expect(state.activeProvider).toEqual({
      provider: 'gemini',
      label: 'Gemini',
      model: 'gemini-2.5-flash',
      failoverActive: false,
    });

    // When all providers are disabled, selectPrimaryProvider returns null ("No AI")
    const allDisabledSnapshot: ProvidersSnapshot = {
      ...SAMPLE_SNAPSHOT,
      providers: SAMPLE_SNAPSHOT.providers.map((p) => ({
        ...p,
        enabled: false,
        connected: false,
      })),
    };
    expect(selectPrimaryProvider(allDisabledSnapshot)).toBeNull();
    const disabledState = hudReducer(state, {
      type: 'providers_snapshot_loaded',
      snapshot: allDisabledSnapshot,
    });
    expect(disabledState.activeProvider).toBeNull();
  });

  it('tracks inline high-stakes confirmation approval and denial state', () => {
    let state = createInitialHudState({ status: 'acting' });

    state = hudReducer(state, {
      type: 'agent_event',
      event: {
        type: 'approval_required',
        request_id: 'req-42',
        action_summary: 'Run terminal command: rm -rf ./tmp-cache',
        reason: 'Permanent file deletion requires confirmation.',
        risk_level: 'critical',
        norm_x: 500,
        norm_y: 500,
      },
    });
    expect(state.approval?.request_id).toBe('req-42');
    expect(state.approval?.risk_level).toBe('critical');

    state = hudReducer(state, { type: 'approval_resolving', resolving: true });
    expect(state.resolvingApproval).toBe(true);

    state = hudReducer(state, {
      type: 'approval_resolved',
      approved: false,
      resolved: true,
    });
    expect(state.approval).toBeNull();
    expect(state.resolvingApproval).toBe(false);
    expect(state.stepSummary).toBe('Action denied');
  });

  it('computes dynamic upward HUD heights cleanly', () => {
    expect(
      computeHudWindowHeight({
        hasApproval: false,
        isPaused: false,
        hasFailoverToast: false,
        hasTickerLine: false,
      }),
    ).toBe(88);

    expect(
      computeHudWindowHeight({
        hasApproval: true,
        isPaused: true,
        hasFailoverToast: true,
        hasTickerLine: true,
      }),
    ).toBeGreaterThan(200);
  });
});

describe('HudApp SSR rendering', () => {
  it('renders Listening state with waveform bars and live transcript', () => {
    const html = renderToStaticMarkup(
      createElement(HudApp, {
        initialListening: true,
        initialTranscript: 'open Chrome and check calendar',
        initialWaveformLevels: [0.2, 0.6, 0.8, 0.4, 0.7, 0.5, 0.3, 0.6],
        initialState: {
          activeProvider: {
            provider: 'colab_tunnel',
            label: 'Colab',
            model: 'qwen4-35b',
            failoverActive: false,
          },
        },
      }),
    );

    expect(html).toContain('Listening');
    expect(html).toContain('Voice waveform active');
    expect(html).toContain('open Chrome and check calendar');
    expect(html).toContain('Colab');
    expect(html).toContain('qwen4-35b');
  });

  it('renders Paused state with Resume/Cancel controls and Failover toast', () => {
    const html = renderToStaticMarkup(
      createElement(HudApp, {
        initialState: {
          status: 'paused',
          pausePayload: {
            reason: 'user_keyboard_override',
            message: 'Paused because user typed on the keyboard.',
          },
          failoverToast: {
            id: 'f1',
            fromProvider: 'colab_tunnel',
            toProvider: 'gemini',
            modelUsed: 'gemini-2.5-flash',
            reason: 'HTTP 503',
            latencyMs: 420,
          },
          activeProvider: {
            provider: 'gemini',
            label: 'Gemini',
            model: 'gemini-2.5-flash',
            failoverActive: true,
          },
        },
      }),
    );

    expect(html).toContain('Paused');
    expect(html).toContain('Paused because user typed on the keyboard.');
    expect(html).toContain('Resume');
    expect(html).toContain('Cancel');
    expect(html).toContain('Failover:');
    expect(html).toContain('gemini-2.5-flash');
  });

  it('renders inline High-Stakes Confirmation pill and compact emerald theme', () => {
    const html = renderToStaticMarkup(
      createElement(HudApp, {
        initialState: {
          status: 'acting',
          approval: {
            request_id: 'req-99',
            action_summary: 'Send email to engineering@company.com',
            reason: 'Sending external email requires confirmation.',
            risk_level: 'high',
          },
          settings: {
            ...DEFAULT_APP_SETTINGS,
            appearance: {
              pill_opacity: 0.85,
              accent_preset: 'emerald',
              hud_compact: true,
              launch_at_startup: false,
            },
          },
        },
      }),
    );

    expect(html).toContain('Acting');
    expect(html).toContain('High-Stakes Confirmation');
    expect(html).toContain('Send email to engineering@company.com');
    expect(html).toContain('Approve');
    expect(html).toContain('Deny');
    expect(html).toContain('opacity:0.85');
  });

  it('renders thin ProvidersPanel wrapper cleanly', () => {
    const html = renderToStaticMarkup(createElement(ProvidersPanel));
    expect(html).toContain('Open Settings');
  });
});
