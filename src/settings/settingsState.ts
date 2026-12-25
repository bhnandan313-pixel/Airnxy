import type {
  AccentPreset,
  ActionSpeed,
  AnyMouseSpeed,
  AppSettings,
  AppSettingsUpdate,
  AppearanceSettings,
  OllamaStatusSnapshot,
  ProviderConfig,
  ProviderHealth,
  ProviderHealthStatus,
  ProviderKind,
  ProvidersSnapshot,
  SafetySettings,
  VoiceSettings,
} from '../types/skydive';

export type SettingsTabId =
  | 'providers'
  | 'routing'
  | 'voice'
  | 'safety'
  | 'appearance';

export interface SettingsTabMeta {
  id: SettingsTabId;
  label: string;
  subtitle: string;
}

export const SETTINGS_TABS: SettingsTabMeta[] = [
  {
    id: 'providers',
    label: 'Providers & Keys',
    subtitle: 'Configure AI endpoints, credentials & health probes',
  },
  {
    id: 'routing',
    label: 'Routing & Failover',
    subtitle: 'Primary/fallback priority chain, timeouts & retries',
  },
  {
    id: 'voice',
    label: 'Voice & Audio',
    subtitle: 'Microphone capture, VAD mode, STT engine & TTS',
  },
  {
    id: 'safety',
    label: 'Agent & Safety',
    subtitle: 'Action pace, hotkey kill-switch & guardrails',
  },
  {
    id: 'appearance',
    label: 'Appearance & HUD',
    subtitle: 'Floating pill opacity, accent & startup behavior',
  },
];

export const CORE_PROVIDER_KINDS: ProviderKind[] = [
  'colab_tunnel',
  'ollama_local',
  'github_copilot',
  'openrouter',
  'gemini',
];

export const OTHER_PROVIDER_KINDS: ProviderKind[] = [
  'anthropic',
  'opencode_zen',
  'opencode_local',
];

export interface ModelPreset {
  id: string;
  label: string;
  vision?: boolean;
  free?: boolean;
}

export const OPENROUTER_PRESETS: ModelPreset[] = [
  { id: 'openrouter/free', label: 'openrouter/free (Auto Free)', free: true },
  {
    id: 'google/gemini-2.5-flash',
    label: 'google/gemini-2.5-flash',
    vision: true,
  },
  {
    id: 'qwen/qwen2.5-vl-72b-instruct:free',
    label: 'qwen/qwen2.5-vl-72b-instruct:free',
    vision: true,
    free: true,
  },
];

export const GEMINI_PRESETS: ModelPreset[] = [
  { id: 'gemini-2.5-flash', label: 'gemini-2.5-flash (Fast)', vision: true },
  { id: 'gemini-2.5-pro', label: 'gemini-2.5-pro (Reasoning)', vision: true },
];

export const COPILOT_DEFAULT_MODELS: ModelPreset[] = [
  { id: 'gpt-4o', label: 'gpt-4o', vision: true },
  { id: 'claude-3.5-sonnet', label: 'claude-3.5-sonnet', vision: true },
  { id: 'o3-mini', label: 'o3-mini', vision: false },
];

export const VOICE_LANGUAGES: { code: string; label: string }[] = [
  { code: 'en-US', label: 'English (US)' },
  { code: 'en-GB', label: 'English (UK)' },
  { code: 'en-IN', label: 'English (India)' },
  { code: 'es-ES', label: 'Spanish' },
  { code: 'fr-FR', label: 'French' },
  { code: 'de-DE', label: 'German' },
  { code: 'ja-JP', label: 'Japanese' },
];

export interface AudioInputOption {
  deviceId: string;
  label: string;
}

export const ACCENT_PRESETS: {
  id: AccentPreset;
  label: string;
  hex: string;
}[] = [
  { id: 'cyan', label: 'Cyan', hex: '#22d3ee' },
  { id: 'slate', label: 'Slate', hex: '#94a3b8' },
  { id: 'emerald', label: 'Emerald', hex: '#34d399' },
];

export const DEFAULT_APP_SETTINGS: AppSettings = {
  voice: {
    device_id: '',
    mode: 'push_to_talk',
    language: 'en-US',
    stt_engine: 'web_speech',
    stt_endpoint: 'http://127.0.0.1:8178/inference',
    tts_enabled: false,
    has_stt_api_key: false,
  },
  safety: {
    action_speed: 'default',
    global_shortcut: 'Ctrl+Shift+Space',
    double_esc_kill_switch: true,
    pause_on_user_input: true,
    require_high_stakes_confirmation: true,
    custom_system_instructions: '',
  },
  appearance: {
    pill_opacity: 0.92,
    accent_preset: 'cyan',
    hud_compact: true,
    launch_at_startup: false,
  },
};

export function resolveProviderHealthDot(
  cfg: ProviderConfig,
  liveHealth?: ProviderHealth | null,
  ollamaLive?: OllamaStatusSnapshot | null,
): {
  status: ProviderHealthStatus;
  label: string;
  latencyMs: number | null;
} {
  if (liveHealth) {
    return {
      status: liveHealth.status,
      label:
        liveHealth.status === 'green'
          ? 'Connected'
          : liveHealth.status === 'yellow'
            ? 'Configured'
            : 'Disconnected',
      latencyMs: liveHealth.latency_ms ?? cfg.last_latency_ms ?? null,
    };
  }

  if (cfg.id === 'ollama_local' && ollamaLive) {
    if (ollamaLive.connected) {
      return {
        status: ollamaLive.model_installed ? 'green' : 'yellow',
        label: ollamaLive.model_installed ? 'Connected' : 'Model missing',
        latencyMs: cfg.last_latency_ms ?? null,
      };
    }
    return {
      status: 'red',
      label: 'Offline',
      latencyMs: cfg.last_latency_ms ?? null,
    };
  }

  if (cfg.last_error) {
    return {
      status: 'red',
      label: 'Error',
      latencyMs: cfg.last_latency_ms ?? null,
    };
  }

  if (cfg.connected) {
    return {
      status: 'green',
      label: 'Connected',
      latencyMs: cfg.last_latency_ms ?? null,
    };
  }

  if (cfg.has_secret || cfg.enabled) {
    return {
      status: 'yellow',
      label: cfg.has_secret ? 'Configured' : 'Needs key / check',
      latencyMs: cfg.last_latency_ms ?? null,
    };
  }

  return {
    status: 'red',
    label: 'Disconnected',
    latencyMs: cfg.last_latency_ms ?? null,
  };
}

export function sortProvidersByPriority(
  providers: ProviderConfig[],
): ProviderConfig[] {
  return [...providers].sort((a, b) => a.priority - b.priority);
}

export function reorderProvidersByIndex(
  providers: ProviderConfig[],
  fromIndex: number,
  toIndex: number,
): ProviderConfig[] {
  const sorted = sortProvidersByPriority(providers);
  if (
    fromIndex < 0 ||
    toIndex < 0 ||
    fromIndex >= sorted.length ||
    toIndex >= sorted.length ||
    fromIndex === toIndex
  ) {
    return sorted;
  }
  const copy = [...sorted];
  const [moved] = copy.splice(fromIndex, 1);
  copy.splice(toIndex, 0, moved);
  return copy.map((item, idx) => ({ ...item, priority: idx }));
}

export function moveProviderByOffset(
  providers: ProviderConfig[],
  providerId: ProviderKind,
  delta: -1 | 1,
): ProviderConfig[] {
  const sorted = sortProvidersByPriority(providers);
  const idx = sorted.findIndex((p) => p.id === providerId);
  if (idx < 0) return sorted;
  return reorderProvidersByIndex(sorted, idx, idx + delta);
}

export function clampTimeoutSecs(value: number): number {
  if (!Number.isFinite(value)) return 12;
  return Math.min(60, Math.max(3, Math.round(value)));
}

export function clampMaxRetries(value: number): number {
  if (!Number.isFinite(value)) return 1;
  return Math.min(3, Math.max(0, Math.round(value)));
}

export function clampPillOpacity(value: number): number {
  if (!Number.isFinite(value)) return 0.92;
  return Math.round(Math.min(1, Math.max(0.4, value)) * 100) / 100;
}

export function normalizeActionSpeed(speed: AnyMouseSpeed): ActionSpeed {
  if (speed === 'slow' || speed === 'deliberate') return 'deliberate';
  if (speed === 'fast') return 'fast';
  return 'default';
}

export function patchRoutingSnapshot(
  snapshot: ProvidersSnapshot,
  patch: Partial<
    Pick<
      ProvidersSnapshot,
      | 'allow_paid_fallback'
      | 'auto_failover'
      | 'request_timeout_secs'
      | 'max_retries'
    >
  >,
): ProvidersSnapshot {
  return {
    ...snapshot,
    allow_paid_fallback:
      patch.allow_paid_fallback ?? snapshot.allow_paid_fallback,
    auto_failover: patch.auto_failover ?? snapshot.auto_failover,
    request_timeout_secs: clampTimeoutSecs(
      patch.request_timeout_secs ?? snapshot.request_timeout_secs,
    ),
    max_retries: clampMaxRetries(patch.max_retries ?? snapshot.max_retries),
  };
}

export function applyAppSettingsPatch(
  current: AppSettings,
  patch: AppSettingsUpdate,
): AppSettings {
  const voice: VoiceSettings = {
    ...current.voice,
    ...(patch.voice ?? {}),
    has_stt_api_key: patch.clear_stt_api_key
      ? false
      : patch.stt_api_key && patch.stt_api_key.trim().length > 0
        ? true
        : current.voice.has_stt_api_key,
  };

  const safety: SafetySettings = {
    ...current.safety,
    ...(patch.safety ?? {}),
    action_speed: normalizeActionSpeed(
      patch.safety?.action_speed ?? current.safety.action_speed,
    ),
  };

  const appearance: AppearanceSettings = {
    ...current.appearance,
    ...(patch.appearance ?? {}),
    pill_opacity: clampPillOpacity(
      patch.appearance?.pill_opacity ?? current.appearance.pill_opacity,
    ),
  };

  return { voice, safety, appearance };
}

export interface ShortcutKeyLike {
  key: string;
  code?: string;
  ctrlKey?: boolean;
  shiftKey?: boolean;
  altKey?: boolean;
  metaKey?: boolean;
}

const MODIFIER_KEYS = new Set([
  'control',
  'ctrl',
  'shift',
  'alt',
  'option',
  'meta',
  'super',
  'os',
]);

export function formatShortcutFromKeyEvent(e: ShortcutKeyLike): string | null {
  const unTrimmed = e.key ?? '';
  const rawKey = unTrimmed.trim();
  const lower = rawKey.toLowerCase();
  if (MODIFIER_KEYS.has(lower)) {
    return null;
  }
  if (!rawKey && unTrimmed !== ' ' && e.code !== 'Space') {
    return null;
  }

  const parts: string[] = [];
  if (e.ctrlKey) parts.push('Ctrl');
  if (e.shiftKey) parts.push('Shift');
  if (e.altKey) parts.push('Alt');
  if (e.metaKey) parts.push('Super');

  let primary: string | null = null;
  if (unTrimmed === ' ' || e.code === 'Space' || lower === 'spacebar' || lower === 'space') {
    primary = 'Space';
  } else if (lower === 'escape' || lower === 'esc') {
    primary = 'Escape';
  } else if (lower === 'arrowup') {
    primary = 'Up';
  } else if (lower === 'arrowdown') {
    primary = 'Down';
  } else if (lower === 'arrowleft') {
    primary = 'Left';
  } else if (lower === 'arrowright') {
    primary = 'Right';
  } else if (lower === 'enter' || lower === 'return') {
    primary = 'Enter';
  } else if (lower === 'tab') {
    primary = 'Tab';
  } else if (lower === 'backspace') {
    primary = 'Backspace';
  } else if (/^f([1-9]|1[0-2])$/i.test(rawKey)) {
    primary = rawKey.toUpperCase();
  } else if (/^[a-z0-9]$/i.test(rawKey)) {
    primary = rawKey.toUpperCase();
  }

  if (!primary) return null;
  parts.push(primary);
  return parts.join('+');
}

export async function enumerateMicrophoneDevices(): Promise<AudioInputOption[]> {
  const fallback: AudioInputOption[] = [
    { deviceId: '', label: 'System Default Microphone' },
  ];
  if (
    typeof navigator === 'undefined' ||
    !navigator.mediaDevices ||
    typeof navigator.mediaDevices.enumerateDevices !== 'function'
  ) {
    return fallback;
  }
  try {
    const devices = await navigator.mediaDevices.enumerateDevices();
    const audioInputs = devices
      .filter((d) => d.kind === 'audioinput')
      .map((d, idx) => ({
        deviceId: d.deviceId,
        label: d.label?.trim() || `Microphone ${idx + 1}`,
      }));
    if (audioInputs.length === 0) {
      return fallback;
    }
    return [fallback[0], ...audioInputs.filter((d) => d.deviceId !== '')];
  } catch {
    return fallback;
  }
}
