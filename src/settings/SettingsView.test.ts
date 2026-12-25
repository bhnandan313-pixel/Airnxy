import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';
import type {
  AppSettings,
  OllamaStatusSnapshot,
  ProviderConfig,
  ProviderHealth,
  ProviderModel,
  ProvidersSnapshot,
} from '../types/skydive';
import { SettingsView } from './SettingsView';
import {
  DEFAULT_APP_SETTINGS,
  applyAppSettingsPatch,
  clampMaxRetries,
  clampPillOpacity,
  clampTimeoutSecs,
  enumerateMicrophoneDevices,
  formatShortcutFromKeyEvent,
  moveProviderByOffset,
  normalizeActionSpeed,
  patchRoutingSnapshot,
  reorderProvidersByIndex,
  resolveProviderHealthDot,
} from './settingsState';
import { AppearanceTab } from './tabs/AppearanceTab';
import { ProvidersTab } from './tabs/ProvidersTab';
import { RoutingTab } from './tabs/RoutingTab';
import { SafetyTab } from './tabs/SafetyTab';
import { VoiceTab } from './tabs/VoiceTab';

function makeProvidersSnapshot(): ProvidersSnapshot {
  const providers: ProviderConfig[] = [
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
      last_latency_ms: 42,
    },
    {
      id: 'ollama_local',
      label: 'Ollama Vision',
      enabled: true,
      priority: 1,
      selected_model: 'qwen3.5:4b',
      vision_model: 'qwen3.5:4b',
      base_url: 'http://127.0.0.1:11434',
      has_secret: false,
      connected: true,
      last_latency_ms: 14,
    },
    {
      id: 'github_copilot',
      label: 'GitHub Copilot',
      enabled: true,
      priority: 2,
      selected_model: 'gpt-4o',
      vision_model: 'gpt-4o',
      base_url: 'https://api.githubcopilot.com',
      has_secret: false,
      connected: false,
    },
    {
      id: 'openrouter',
      label: 'OpenRouter',
      enabled: true,
      priority: 3,
      selected_model: 'openrouter/free',
      vision_model: 'qwen/qwen2.5-vl-72b-instruct:free',
      base_url: 'https://openrouter.ai/api/v1',
      has_secret: true,
      connected: true,
      http_referer: 'https://airnxy.app',
      x_title: 'Airnxy Desktop',
    },
    {
      id: 'gemini',
      label: 'Gemini API',
      enabled: false,
      priority: 4,
      selected_model: 'gemini-2.5-flash',
      vision_model: 'gemini-2.5-flash',
      base_url: 'https://generativelanguage.googleapis.com/v1beta',
      has_secret: false,
      connected: false,
      last_error: 'Missing API key',
    },
    {
      id: 'anthropic',
      label: 'Anthropic',
      enabled: false,
      priority: 5,
      selected_model: 'claude-3-5-sonnet-latest',
      vision_model: 'claude-3-5-sonnet-latest',
      base_url: 'https://api.anthropic.com/v1',
      has_secret: false,
      connected: false,
    },
  ];

  return {
    providers,
    allow_paid_fallback: false,
    auto_failover: true,
    request_timeout_secs: 12,
    max_retries: 1,
  };
}

describe('settingsState pure controllers (all 5 tabs)', () => {
  it('reorders providers via drag-and-drop index and accessible Up/Down offsets', () => {
    const snap = makeProvidersSnapshot();

    // Drag index 3 (openrouter) to index 0 (primary)
    const dragged = reorderProvidersByIndex(snap.providers, 3, 0);
    expect(dragged.map((p) => p.id)).toEqual([
      'openrouter',
      'colab_tunnel',
      'ollama_local',
      'github_copilot',
      'gemini',
      'anthropic',
    ]);
    expect(dragged.map((p) => p.priority)).toEqual([0, 1, 2, 3, 4, 5]);

    // Move ollama_local up by 1
    const movedUp = moveProviderByOffset(dragged, 'ollama_local', -1);
    expect(movedUp[1].id).toBe('ollama_local');
    expect(movedUp[2].id).toBe('colab_tunnel');

    // Out-of-bounds move is a safe no-op
    const topNoop = moveProviderByOffset(movedUp, 'openrouter', -1);
    expect(topNoop[0].id).toBe('openrouter');
  });

  it('clamps routing timeout (3..60s) and retry counts (0..3)', () => {
    expect(clampTimeoutSecs(1)).toBe(3);
    expect(clampTimeoutSecs(120)).toBe(60);
    expect(clampTimeoutSecs(Number.NaN)).toBe(12);

    expect(clampMaxRetries(-2)).toBe(0);
    expect(clampMaxRetries(9)).toBe(3);
    expect(clampMaxRetries(2.4)).toBe(2);

    const updated = patchRoutingSnapshot(makeProvidersSnapshot(), {
      allow_paid_fallback: true,
      auto_failover: false,
      request_timeout_secs: 25,
      max_retries: 3,
    });
    expect(updated.allow_paid_fallback).toBe(true);
    expect(updated.auto_failover).toBe(false);
    expect(updated.request_timeout_secs).toBe(25);
    expect(updated.max_retries).toBe(3);
  });

  it('resolves green/yellow/red provider health dots accurately', () => {
    const snap = makeProvidersSnapshot();
    const colab = snap.providers[0];
    const copilot = snap.providers[2];
    const gemini = snap.providers[4];

    expect(resolveProviderHealthDot(colab).status).toBe('green');
    expect(resolveProviderHealthDot(colab).latencyMs).toBe(42);
    expect(resolveProviderHealthDot(copilot).status).toBe('yellow');
    expect(resolveProviderHealthDot(gemini).status).toBe('red');

    const livePing: ProviderHealth = {
      id: 'gemini',
      status: 'green',
      latency_ms: 88,
      message: 'OK',
      checked_at_ms: 1700000000,
    };
    const resolved = resolveProviderHealthDot(gemini, livePing);
    expect(resolved.status).toBe('green');
    expect(resolved.latencyMs).toBe(88);
  });

  it('updates Voice, Safety, and Appearance settings safely without exposing STT secret', async () => {
    const base: AppSettings = structuredClone(DEFAULT_APP_SETTINGS);

    const withKey = applyAppSettingsPatch(base, {
      voice: {
        mode: 'continuous_vad',
        stt_engine: 'whisper_api',
        language: 'en-GB',
        tts_enabled: true,
      },
      stt_api_key: 'sk-write-only-secret',
    });
    expect(withKey.voice.mode).toBe('continuous_vad');
    expect(withKey.voice.stt_engine).toBe('whisper_api');
    expect(withKey.voice.has_stt_api_key).toBe(true);
    expect(JSON.stringify(withKey)).not.toContain('sk-write-only-secret');

    const cleared = applyAppSettingsPatch(withKey, {
      clear_stt_api_key: true,
    });
    expect(cleared.voice.has_stt_api_key).toBe(false);

    const withSafety = applyAppSettingsPatch(cleared, {
      safety: {
        action_speed: 'slow',
        double_esc_kill_switch: false,
        pause_on_user_input: true,
        require_high_stakes_confirmation: true,
        custom_system_instructions: 'Never delete production files.',
      },
    });
    expect(normalizeActionSpeed('slow')).toBe('deliberate');
    expect(withSafety.safety.action_speed).toBe('deliberate');
    expect(withSafety.safety.double_esc_kill_switch).toBe(false);

    const withAppearance = applyAppSettingsPatch(withSafety, {
      appearance: {
        pill_opacity: 0.15,
        accent_preset: 'emerald',
        hud_compact: false,
        launch_at_startup: true,
      },
    });
    expect(clampPillOpacity(1.4)).toBe(1);
    expect(withAppearance.appearance.pill_opacity).toBe(0.4);
    expect(withAppearance.appearance.accent_preset).toBe('emerald');
    expect(withAppearance.appearance.hud_compact).toBe(false);
    expect(withAppearance.appearance.launch_at_startup).toBe(true);

    expect(
      formatShortcutFromKeyEvent({
        key: ' ',
        code: 'Space',
        ctrlKey: true,
        shiftKey: true,
      }),
    ).toBe('Ctrl+Shift+Space');
    expect(
      formatShortcutFromKeyEvent({
        key: 'Shift',
        shiftKey: true,
      }),
    ).toBeNull();

    const mics = await enumerateMicrophoneDevices();
    expect(mics[0]).toEqual({
      deviceId: '',
      label: 'System Default Microphone',
    });
  });
});

describe('SettingsView & 5 tabs renderToStaticMarkup', () => {
  const noop = () => {};
  const snapshot = makeProvidersSnapshot();
  const ollamaLive: OllamaStatusSnapshot = {
    enabled: true,
    connected: true,
    base_url: 'http://127.0.0.1:11434',
    selected_model: 'qwen3.5:4b',
    vision_model: 'qwen3.5:4b',
    model_installed: true,
    loaded_in_vram: true,
    installed_models: ['qwen3.5:4b', 'llama3.2-vision:11b'],
  };
  const ollamaModels: ProviderModel[] = [
    {
      id: 'qwen3.5:4b',
      name: 'qwen3.5:4b',
      provider: 'ollama_local',
      supports_vision: true,
      is_free: true,
    },
  ];

  it('renders SettingsView with all 5 tab labels', () => {
    const html = renderToStaticMarkup(
      createElement(SettingsView, {
        settings: DEFAULT_APP_SETTINGS,
        providersSnapshot: snapshot,
        ollamaStatus: ollamaLive,
        modelsByProvider: { ollama_local: ollamaModels },
        healthByProvider: {},
        busyProvider: null,
        deviceFlow: null,
        onUpdateProvider: noop,
        onRemoveSecret: noop,
        onTestConnection: noop,
        onListModels: noop,
        onStartCopilotLogin: noop,
        onCompleteCopilotLogin: noop,
        onReorderProviders: noop,
        onSetRoutingConfig: noop,
        onResetCooldowns: noop,
        onUpdateSettings: noop,
        onUpdateShortcut: noop,
      }),
    );

    expect(html).toContain('Providers &amp; Keys');
    expect(html).toContain('Routing &amp; Failover');
    expect(html).toContain('Voice &amp; Audio');
    expect(html).toContain('Agent &amp; Safety');
    expect(html).toContain('Appearance &amp; HUD');
  });

  it('renders ProvidersTab with 5 core providers, latency ms, status dots, and Ollama badge', () => {
    const html = renderToStaticMarkup(
      createElement(ProvidersTab, {
        snapshot,
        ollamaStatus: ollamaLive,
        modelsByProvider: { ollama_local: ollamaModels },
        healthByProvider: {
          colab_tunnel: {
            id: 'colab_tunnel',
            status: 'green',
            latency_ms: 42,
            message: 'Healthy',
            checked_at_ms: 1700000000,
          },
        },
        busyProvider: null,
        deviceFlow: null,
        onUpdateProvider: noop,
        onRemoveSecret: noop,
        onTestConnection: noop,
        onListModels: noop,
        onStartCopilotLogin: noop,
        onCompleteCopilotLogin: noop,
      }),
    );

    expect(html).toContain('Colab Tunnel');
    expect(html).toContain('Test Tunnel Latency');
    expect(html).toContain('42 ms');
    expect(html).toContain('Ollama Vision');
    expect(html).toContain('768px / num_ctx 4096');
    expect(html).toContain('GitHub Copilot');
    expect(html).toContain('Sign in with GitHub Device Flow');
    expect(html).toContain('OpenRouter');
    expect(html).toContain('HTTP-Referer');
    expect(html).toContain('X-Title');
    expect(html).toContain('Gemini API');
    expect(html).toContain('gemini-2.5-flash');
    expect(html).toContain('gemini-2.5-pro');
    expect(html).toContain('Other Providers (1)');
    expect(html).toContain('data-health-status="green"');
    expect(html).toContain('data-health-status="yellow"');
    expect(html).toContain('data-health-status="red"');
  });

  it('renders RoutingTab with priority list, timeout slider, retries, and Reset Cooldowns', () => {
    const html = renderToStaticMarkup(
      createElement(RoutingTab, {
        snapshot,
        onReorderProviders: noop,
        onSetRoutingConfig: noop,
        onResetCooldowns: noop,
      }),
    );

    expect(html).toContain('#1 Primary');
    expect(html).toContain('#2 Fallback');
    expect(html).toContain('12s');
    expect(html).toContain('Retries Before Failover');
    expect(html).toContain('Auto-Failover');
    expect(html).toContain('Allow Paid OpenRouter Fallback');
    expect(html).toContain('Reset Cooldowns');
  });

  it('renders VoiceTab with mic selector, capture modes, STT engines, and write-only key badge', () => {
    const html = renderToStaticMarkup(
      createElement(VoiceTab, {
        voice: {
          ...DEFAULT_APP_SETTINGS.voice,
          stt_engine: 'whisper_api',
          has_stt_api_key: true,
        },
        initialDevices: [
          { deviceId: '', label: 'System Default Microphone' },
          { deviceId: 'mic-1', label: 'USB Condenser Mic' },
        ],
        onUpdateSettings: noop,
      }),
    );

    expect(html).toContain('USB Condenser Mic');
    expect(html).toContain('Push-to-Talk');
    expect(html).toContain('Wake / Continuous');
    expect(html).toContain('Web Speech API');
    expect(html).toContain('Local Whisper');
    expect(html).toContain('Whisper API');
    expect(html).toContain('Configured');
    expect(html).toContain('TTS Voice Feedback');
  });

  it('renders SafetyTab with speed options, hotkey recorder, toggles, and instructions', () => {
    const html = renderToStaticMarkup(
      createElement(SafetyTab, {
        safety: {
          ...DEFAULT_APP_SETTINGS.safety,
          custom_system_instructions: 'Confirm before rm.',
        },
        onUpdateSettings: noop,
        onUpdateShortcut: noop,
      }),
    );

    expect(html).toContain('Deliberate');
    expect(html).toContain('Default');
    expect(html).toContain('Fast');
    expect(html).toContain('Ctrl+Shift+Space');
    expect(html).toContain('Double-Esc Kill Switch');
    expect(html).toContain('Pause on User Input Override');
    expect(html).toContain('High-Stakes Action Confirmation');
    expect(html).toContain('Confirm before rm.');
  });

  it('renders AppearanceTab with pill opacity, accent presets, HUD mode, and startup toggle', () => {
    const html = renderToStaticMarkup(
      createElement(AppearanceTab, {
        appearance: DEFAULT_APP_SETTINGS.appearance,
        onUpdateSettings: noop,
      }),
    );

    expect(html).toContain('0.92 (92%)');
    expect(html).toContain('Cyan');
    expect(html).toContain('Slate');
    expect(html).toContain('Emerald');
    expect(html).toContain('Compact');
    expect(html).toContain('Expanded');
    expect(html).toContain('Launch at Startup');
  });
});
