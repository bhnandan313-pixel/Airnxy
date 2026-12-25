import type {
  AgentEvent,
  AgentMode,
  AppSettings,
  ApprovalRequest,
  FailoverToastPayload,
  HudStatusState,
  PauseEventPayload,
  ProviderKind,
  ProvidersSnapshot,
  AccentPreset,
} from '../types/skydive';

export interface HudProviderBadge {
  provider: ProviderKind;
  label: string;
  model: string;
  failoverActive: boolean;
}

export interface HudFailoverToast {
  id: string;
  fromProvider: ProviderKind;
  toProvider: ProviderKind;
  modelUsed: string;
  reason: string;
  latencyMs: number;
}

export interface HudState {
  status: HudStatusState;
  mode: AgentMode;
  stepSummary: string;
  activeProvider: HudProviderBadge | null;
  approval: ApprovalRequest | null;
  resolvingApproval: boolean;
  pausePayload: PauseEventPayload | null;
  failoverToast: HudFailoverToast | null;
  lastError: string | null;
  settings: AppSettings;
}

export const PROVIDER_SHORT_LABELS: Record<ProviderKind, string> = {
  colab_tunnel: 'Colab',
  ollama_local: 'Ollama',
  github_copilot: 'Copilot',
  openrouter: 'OpenRouter',
  gemini: 'Gemini',
  anthropic: 'Anthropic',
  opencode_zen: 'OpenCode',
  opencode_local: 'Local',
};

export interface AccentPresetStyle {
  hex: string;
  borderClass: string;
  textClass: string;
  softBgClass: string;
  glowRgba: string;
}

export const ACCENT_PRESETS: Record<AccentPreset, AccentPresetStyle> = {
  cyan: {
    hex: '#22d3ee',
    borderClass: 'border-cyan-400/35',
    textClass: 'text-cyan-300',
    softBgClass: 'bg-cyan-400/15',
    glowRgba: 'rgba(34, 211, 238, 0.25)',
  },
  slate: {
    hex: '#94a3b8',
    borderClass: 'border-slate-400/35',
    textClass: 'text-slate-200',
    softBgClass: 'bg-slate-400/15',
    glowRgba: 'rgba(148, 163, 184, 0.22)',
  },
  emerald: {
    hex: '#34d399',
    borderClass: 'border-emerald-400/35',
    textClass: 'text-emerald-300',
    softBgClass: 'bg-emerald-400/15',
    glowRgba: 'rgba(52, 211, 153, 0.25)',
  },
};

export const DEFAULT_APP_SETTINGS: AppSettings = {
  voice: {
    device_id: 'default',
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
    pill_opacity: 0.9,
    accent_preset: 'cyan',
    hud_compact: false,
    launch_at_startup: false,
  },
};

export function createInitialHudState(
  overrides: Partial<HudState> = {},
): HudState {
  return {
    status: 'idle',
    mode: 'guide',
    stepSummary: '',
    activeProvider: null,
    approval: null,
    resolvingApproval: false,
    pausePayload: null,
    failoverToast: null,
    lastError: null,
    settings: DEFAULT_APP_SETTINGS,
    ...overrides,
  };
}

export function selectPrimaryProvider(
  snapshot: ProvidersSnapshot,
): HudProviderBadge | null {
  if (!snapshot.providers.length) return null;
  const sorted = [...snapshot.providers].sort(
    (a, b) => a.priority - b.priority,
  );
  const chosen =
    sorted.find((p) => p.enabled && p.connected) ??
    sorted.find((p) => p.enabled) ??
    null;
  if (!chosen) return null;
  return {
    provider: chosen.id,
    label: PROVIDER_SHORT_LABELS[chosen.id] ?? chosen.label,
    model: chosen.selected_model,
    failoverActive: false,
  };
}

export function statusFromAgentStage(stage: string): HudStatusState {
  const s = stage.toLowerCase();
  if (s === 'paused') return 'paused';
  if (s === 'acting' || s === 'browser' || s === 'vision') return 'acting';
  return 'thinking';
}

export type HudAction =
  | { type: 'providers_snapshot_loaded'; snapshot: ProvidersSnapshot }
  | { type: 'settings_loaded'; settings: AppSettings }
  | { type: 'mode_changed'; mode: AgentMode }
  | { type: 'voice_listening_changed'; listening: boolean }
  | { type: 'prompt_submitted'; prompt: string }
  | { type: 'agent_event'; event: AgentEvent }
  | { type: 'failover_event'; payload: FailoverToastPayload }
  | { type: 'dismiss_failover_toast' }
  | { type: 'agent_paused_event'; payload: PauseEventPayload }
  | { type: 'killswitch_event'; reason: string }
  | { type: 'approval_resolving'; resolving: boolean }
  | { type: 'approval_resolved'; approved: boolean; resolved: boolean }
  | { type: 'local_resumed' }
  | { type: 'local_stopped'; reason?: string };

export function hudReducer(state: HudState, action: HudAction): HudState {
  switch (action.type) {
    case 'providers_snapshot_loaded': {
      const badge = selectPrimaryProvider(action.snapshot);
      return {
        ...state,
        activeProvider: badge,
      };
    }
    case 'settings_loaded':
      return {
        ...state,
        settings: action.settings,
      };
    case 'mode_changed':
      return {
        ...state,
        mode: action.mode,
      };
    case 'voice_listening_changed': {
      if (action.listening) {
        return state.status === 'idle'
          ? { ...state, status: 'listening', lastError: null }
          : state;
      }
      return state.status === 'listening'
        ? { ...state, status: 'idle' }
        : state;
    }
    case 'prompt_submitted':
      return {
        ...state,
        status: 'thinking',
        stepSummary: `Starting: ${action.prompt}`,
        lastError: null,
        pausePayload: null,
        approval: null,
      };
    case 'agent_event': {
      const ev = action.event;
      switch (ev.type) {
        case 'status': {
          const nextStatus = statusFromAgentStage(ev.stage);
          let nextProvider = state.activeProvider;
          if (ev.provider) {
            nextProvider = {
              provider: ev.provider,
              label: PROVIDER_SHORT_LABELS[ev.provider] ?? ev.provider,
              model: ev.model ?? state.activeProvider?.model ?? '',
              failoverActive:
                state.activeProvider?.provider === ev.provider
                  ? Boolean(state.activeProvider?.failoverActive)
                  : false,
            };
          }
          return {
            ...state,
            status: nextStatus,
            stepSummary: ev.message,
            activeProvider: nextProvider,
            pausePayload:
              nextStatus === 'paused' ? state.pausePayload : null,
          };
        }
        case 'step_completed': {
          const step = ev.step;
          return {
            ...state,
            stepSummary: step.summary,
            activeProvider: {
              provider: step.provider,
              label: PROVIDER_SHORT_LABELS[step.provider] ?? step.provider,
              model: step.model,
              failoverActive:
                state.activeProvider?.provider === step.provider
                  ? Boolean(state.activeProvider?.failoverActive)
                  : false,
            },
          };
        }
        case 'provider_failover': {
          const label =
            PROVIDER_SHORT_LABELS[ev.to_provider] ?? ev.to_provider;
          return {
            ...state,
            activeProvider: {
              provider: ev.to_provider,
              label,
              model: ev.model_used,
              failoverActive: true,
            },
            failoverToast: {
              id: `${ev.from_provider}-${ev.to_provider}-${ev.model_used}`,
              fromProvider: ev.from_provider,
              toProvider: ev.to_provider,
              modelUsed: ev.model_used,
              reason: ev.reason,
              latencyMs: 0,
            },
          };
        }
        case 'approval_required':
          return {
            ...state,
            approval: {
              request_id: ev.request_id,
              action_summary: ev.action_summary,
              reason: ev.reason,
              risk_level: ev.risk_level,
              norm_x: ev.norm_x,
              norm_y: ev.norm_y,
            },
            stepSummary: `Waiting for approval: ${ev.action_summary}`,
          };
        case 'paused':
          return {
            ...state,
            status: 'paused',
            pausePayload: {
              reason: ev.reason,
              message: ev.message,
            },
            stepSummary: ev.message,
          };
        case 'resumed':
          return {
            ...state,
            status: 'thinking',
            pausePayload: null,
            stepSummary: 'Resumed execution…',
          };
        case 'assistant_message':
          return {
            ...state,
            stepSummary: ev.text,
          };
        case 'aborted':
          return {
            ...state,
            status: 'idle',
            approval: null,
            pausePayload: null,
            stepSummary: `Stopped: ${ev.reason}`,
          };
        case 'error':
          return {
            ...state,
            status: 'idle',
            approval: null,
            pausePayload: null,
            lastError: ev.message,
            stepSummary: `Error: ${ev.message}`,
          };
        case 'done':
          return {
            ...state,
            status: 'idle',
            approval: null,
            pausePayload: null,
            stepSummary: state.stepSummary || 'Finished',
          };
        case 'ghost_cursor':
        case 'route_changed':
          return state;
      }
    }
    case 'failover_event': {
      const p = action.payload;
      const label = PROVIDER_SHORT_LABELS[p.to_provider] ?? p.to_provider;
      return {
        ...state,
        activeProvider: {
          provider: p.to_provider,
          label,
          model: p.model_used,
          failoverActive: true,
        },
        failoverToast: {
          id: `${p.from_provider}-${p.to_provider}-${p.latency_ms}`,
          fromProvider: p.from_provider,
          toProvider: p.to_provider,
          modelUsed: p.model_used,
          reason: p.reason,
          latencyMs: p.latency_ms,
        },
      };
    }
    case 'dismiss_failover_toast':
      return {
        ...state,
        failoverToast: null,
      };
    case 'agent_paused_event':
      return {
        ...state,
        status: 'paused',
        pausePayload: action.payload,
        stepSummary: action.payload.message,
      };
    case 'killswitch_event':
      return {
        ...state,
        status: 'idle',
        approval: null,
        pausePayload: null,
        stepSummary: `Emergency stop (${action.reason})`,
      };
    case 'approval_resolving':
      return {
        ...state,
        resolvingApproval: action.resolving,
      };
    case 'approval_resolved':
      return {
        ...state,
        approval: null,
        resolvingApproval: false,
        stepSummary: action.resolved
          ? action.approved
            ? 'Approval granted'
            : 'Action denied'
          : 'This approval request is no longer active',
      };
    case 'local_resumed':
      return {
        ...state,
        status: 'thinking',
        pausePayload: null,
        stepSummary: 'Resuming…',
      };
    case 'local_stopped':
      return {
        ...state,
        status: 'idle',
        approval: null,
        pausePayload: null,
        stepSummary: action.reason ?? 'Stop requested',
      };
  }
}
