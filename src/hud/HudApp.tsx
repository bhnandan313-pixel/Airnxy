import { useEffect, useReducer, useRef, useState } from 'react';
import type { FormEvent } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import {
  getCurrentWindow,
  PhysicalPosition,
  PhysicalSize,
} from '@tauri-apps/api/window';
import {
  AlertTriangle,
  ArrowDown,
  GripHorizontal,
  Mic,
  MicOff,
  MousePointerClick,
  Pause,
  Play,
  Send,
  Settings,
  Sparkles,
  Square,
  X,
} from 'lucide-react';
import type {
  AgentEvent,
  AgentMode,
  AppSettings,
  FailoverToastPayload,
  HudStatusState,
  PauseEventPayload,
  ProvidersSnapshot,
} from '../types/skydive';
import {
  dispatchVoicePrompt,
  useVoicePipeline,
} from '../voice/useVoicePipeline';
import { ApprovalBanner } from './components/ApprovalBanner';
import { ModeIndicator } from './components/ModeIndicator';
import { OllamaIndicator } from './components/OllamaIndicator';
import { WaveformMeter } from './components/WaveformMeter';
import {
  ACCENT_PRESETS,
  createInitialHudState,
  DEFAULT_APP_SETTINGS,
  hudReducer,
  PROVIDER_SHORT_LABELS,
  selectPrimaryProvider,
  type HudState,
} from './hudState';

export {
  ACCENT_PRESETS,
  createInitialHudState,
  DEFAULT_APP_SETTINGS,
  hudReducer,
  PROVIDER_SHORT_LABELS,
  selectPrimaryProvider,
};

const STATUS_BADGE_CONFIG: Record<
  HudStatusState,
  { label: string; dotClass: string; badgeClass: string }
> = {
  idle: {
    label: 'Idle',
    dotClass: 'bg-slate-400',
    badgeClass: 'border-slate-500/35 bg-slate-800/70 text-slate-300',
  },
  listening: {
    label: 'Listening',
    dotClass: 'bg-cyan-400 animate-pulse shadow-[0_0_8px_#22d3ee]',
    badgeClass: 'border-cyan-400/45 bg-cyan-500/15 text-cyan-200',
  },
  thinking: {
    label: 'Thinking',
    dotClass: 'bg-violet-400 animate-pulse shadow-[0_0_8px_#a78bfa]',
    badgeClass: 'border-violet-400/45 bg-violet-500/15 text-violet-200',
  },
  acting: {
    label: 'Acting',
    dotClass: 'bg-emerald-400 animate-pulse shadow-[0_0_8px_#34d399]',
    badgeClass: 'border-emerald-400/45 bg-emerald-500/15 text-emerald-200',
  },
  paused: {
    label: 'Paused',
    dotClass: 'bg-amber-400 shadow-[0_0_8px_#fbbf24]',
    badgeClass: 'border-amber-400/45 bg-amber-500/15 text-amber-200',
  },
};

export const COLLAPSED_HUD_HEIGHT = 88;

export function computeHudWindowHeight(opts: {
  hasApproval: boolean;
  isPaused: boolean;
  hasFailoverToast: boolean;
  hasTickerLine: boolean;
}): number {
  let height = COLLAPSED_HUD_HEIGHT;
  if (opts.hasTickerLine) height += 22;
  if (opts.hasFailoverToast) height += 44;
  if (opts.isPaused) height += 54;
  if (opts.hasApproval) height += 88;
  return Math.min(300, height);
}

async function resizeHudKeepBottomAnchor(targetLogicalHeight: number) {
  try {
    const win = getCurrentWindow();
    const scale = await win.scaleFactor();
    const pos = await win.outerPosition();
    const size = await win.outerSize();
    const nextHeightPx = Math.max(
      Math.round(72 * scale),
      Math.round(targetLogicalHeight * scale),
    );
    if (Math.abs(size.height - nextHeightPx) <= 2) return;

    const bottomY = pos.y + size.height;
    const nextY = bottomY - nextHeightPx;

    if (nextHeightPx > size.height) {
      await win.setPosition(new PhysicalPosition(pos.x, nextY));
      await win.setSize(new PhysicalSize(size.width, nextHeightPx));
    } else {
      await win.setSize(new PhysicalSize(size.width, nextHeightPx));
      await win.setPosition(new PhysicalPosition(pos.x, nextY));
    }
  } catch {
    // Running in browser preview or SSR test environment
  }
}

export interface HudAppProps {
  initialState?: Partial<HudState>;
  initialTranscript?: string;
  initialWaveformLevels?: number[];
  initialListening?: boolean;
}

export function HudApp({
  initialState,
  initialTranscript = '',
  initialWaveformLevels,
  initialListening = false,
}: HudAppProps) {
  const [state, dispatch] = useReducer(
    hudReducer,
    initialState,
    createInitialHudState,
  );
  const [promptInput, setPromptInput] = useState('');
  const lastHeightRef = useRef<number>(COLLAPSED_HUD_HEIGHT);

  const voice = useVoicePipeline({
    voiceSettings: state.settings.voice,
    mode: state.mode,
    actionSpeed: state.settings.safety.action_speed,
    hudStatus: state.status,
    onDispatch: (res) => {
      if (res.dispatched) {
        dispatch({ type: 'prompt_submitted', prompt: res.cleanedPrompt });
      }
    },
  });

  const isListening = initialListening || voice.isListening;
  const effectiveStatus: HudStatusState =
    isListening && state.status === 'idle' ? 'listening' : state.status;
  const liveTranscript = voice.liveTranscript || initialTranscript;
  const waveformLevels = initialWaveformLevels ?? voice.waveformBars;

  // Sync voice listening transitions into HUD reducer
  useEffect(() => {
    dispatch({
      type: 'voice_listening_changed',
      listening: voice.isListening,
    });
  }, [voice.isListening]);

  // Load initial providers snapshot & app settings, subscribe to Tauri events
  useEffect(() => {
    let disposed = false;

    void invoke<ProvidersSnapshot>('get_providers_snapshot')
      .then((snapshot) => {
        if (!disposed) {
          dispatch({ type: 'providers_snapshot_loaded', snapshot });
        }
      })
      .catch(() => {});

    void invoke<AppSettings>('get_app_settings')
      .then((settings) => {
        if (!disposed) {
          dispatch({ type: 'settings_loaded', settings });
        }
      })
      .catch(() => {});

    const agentUnlisten = listen<AgentEvent>(
      'airnxy://agent-event',
      ({ payload }) => {
        if (!disposed) {
          dispatch({ type: 'agent_event', event: payload });
        }
      },
    );

    const failoverUnlisten = listen<FailoverToastPayload>(
      'airnxy://failover',
      ({ payload }) => {
        if (!disposed) {
          dispatch({ type: 'failover_event', payload });
        }
      },
    );

    const pausedUnlisten = listen<PauseEventPayload>(
      'airnxy://agent-paused',
      ({ payload }) => {
        if (!disposed) {
          dispatch({ type: 'agent_paused_event', payload });
        }
      },
    );

    const settingsUnlisten = listen<AppSettings>(
      'airnxy://settings-updated',
      ({ payload }) => {
        if (!disposed) {
          dispatch({ type: 'settings_loaded', settings: payload });
        }
      },
    );

    const ksUnlisten = listen<string>('airnxy://killswitch', ({ payload }) => {
      if (!disposed) {
        dispatch({ type: 'killswitch_event', reason: payload });
      }
    });

    return () => {
      disposed = true;
      void agentUnlisten.then((fn) => fn());
      void failoverUnlisten.then((fn) => fn());
      void pausedUnlisten.then((fn) => fn());
      void settingsUnlisten.then((fn) => fn());
      void ksUnlisten.then((fn) => fn());
    };
  }, []);

  // Auto-dismiss failover toast after 6s
  useEffect(() => {
    if (!state.failoverToast) return;
    const timer = window.setTimeout(() => {
      dispatch({ type: 'dismiss_failover_toast' });
    }, 6000);
    return () => window.clearTimeout(timer);
  }, [state.failoverToast]);

  const tickerText = liveTranscript
    ? liveTranscript
    : voice.voiceError
      ? voice.voiceError
      : state.stepSummary;

  const targetLogicalHeight = computeHudWindowHeight({
    hasApproval: Boolean(state.approval),
    isPaused: effectiveStatus === 'paused',
    hasFailoverToast: Boolean(state.failoverToast),
    hasTickerLine: Boolean(tickerText),
  });

  // Resize window upward cleanly when drawers/banners appear
  useEffect(() => {
    if (lastHeightRef.current === targetLogicalHeight) return;
    lastHeightRef.current = targetLogicalHeight;
    void resizeHudKeepBottomAnchor(targetLogicalHeight);
  }, [targetLogicalHeight]);

  const handleSubmitPrompt = async (e: FormEvent) => {
    e.preventDefault();
    const trimmed = promptInput.trim();
    if (!trimmed) return;

    try {
      const res = await dispatchVoicePrompt({
        rawTranscript: trimmed,
        mode: state.mode,
        mouseSpeed: state.settings.safety.action_speed,
        hudStatus: effectiveStatus,
      });
      if (res.dispatched) {
        dispatch({ type: 'prompt_submitted', prompt: res.cleanedPrompt });
        setPromptInput('');
      }
    } catch (err) {
      dispatch({
        type: 'agent_event',
        event: { type: 'error', message: String(err) },
      });
    }
  };

  const handleStop = async () => {
    voice.cancelListening();
    try {
      await invoke('emergency_stop');
      dispatch({ type: 'local_stopped', reason: 'Stop requested' });
    } catch (err) {
      dispatch({
        type: 'local_stopped',
        reason: `Stop failed: ${String(err)}`,
      });
    }
  };

  const handleResume = async () => {
    try {
      await invoke('resume_agent');
      dispatch({ type: 'local_resumed' });
    } catch (err) {
      dispatch({
        type: 'agent_event',
        event: { type: 'error', message: String(err) },
      });
    }
  };

  const handleCancelPaused = async () => {
    try {
      await invoke('cancel_agent');
      dispatch({ type: 'local_stopped', reason: 'Task cancelled' });
    } catch (err) {
      dispatch({
        type: 'local_stopped',
        reason: `Cancel failed: ${String(err)}`,
      });
    }
  };

  const handleApproval = async (approved: boolean) => {
    if (!state.approval) return;
    dispatch({ type: 'approval_resolving', resolving: true });
    try {
      const resolved = await invoke<boolean>('resolve_approval', {
        requestId: state.approval.request_id,
        approved,
      });
      dispatch({ type: 'approval_resolved', approved, resolved });
    } catch {
      dispatch({ type: 'approval_resolved', approved, resolved: false });
    }
  };

  const handleOpenSettings = async () => {
    try {
      await invoke('open_workspace_window', { tab: 'settings' });
    } catch {
      // Ignore outside Tauri
    }
  };

  const handleModeChange = (nextMode: AgentMode) => {
    dispatch({ type: 'mode_changed', mode: nextMode });
  };

  const accent =
    ACCENT_PRESETS[state.settings.appearance.accent_preset] ??
    ACCENT_PRESETS.cyan;
  const pillOpacity = Math.min(
    1,
    Math.max(0.4, state.settings.appearance.pill_opacity ?? 0.9),
  );
  const compact = state.settings.appearance.hud_compact;
  const statusCfg = STATUS_BADGE_CONFIG[effectiveStatus];
  const isRunning =
    effectiveStatus === 'thinking' ||
    effectiveStatus === 'acting' ||
    effectiveStatus === 'paused';

  return (
    <div className="flex h-full w-full flex-col items-center justify-end gap-1.5 p-1.5 select-none">
      {/* Failover Toast Banner (stacks above HUD) */}
      {state.failoverToast && (
        <div
          role="status"
          aria-label="Provider failover notice"
          className="animate-skydive-pop flex w-full max-w-[644px] items-center justify-between gap-2 rounded-2xl border border-amber-400/35 bg-slate-950/95 px-3 py-1.5 text-[11px] text-amber-100 shadow-lg backdrop-blur-xl"
        >
          <div className="flex min-w-0 items-center gap-2">
            <AlertTriangle className="h-3.5 w-3.5 shrink-0 text-amber-400" />
            <span className="truncate">
              Failover:{' '}
              <strong>
                {PROVIDER_SHORT_LABELS[state.failoverToast.fromProvider] ??
                  state.failoverToast.fromProvider}
              </strong>{' '}
              →{' '}
              <strong>
                {PROVIDER_SHORT_LABELS[state.failoverToast.toProvider] ??
                  state.failoverToast.toProvider}
              </strong>{' '}
              <span className="text-slate-400">
                ({state.failoverToast.modelUsed}) · {state.failoverToast.reason}
              </span>
            </span>
          </div>
          <button
            type="button"
            aria-label="Dismiss failover notice"
            onClick={() => dispatch({ type: 'dismiss_failover_toast' })}
            className="rounded-full p-0.5 text-slate-400 hover:bg-white/10 hover:text-white"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      )}

      {/* Paused Resume / Cancel Pill */}
      {effectiveStatus === 'paused' && (
        <section
          role="region"
          aria-label="Agent paused controls"
          className="animate-skydive-pop flex w-full max-w-[644px] items-center justify-between gap-3 rounded-2xl border border-amber-400/45 bg-slate-950/95 px-3.5 py-2 text-xs text-slate-100 shadow-[0_14px_38px_rgba(0,0,0,0.65)] backdrop-blur-xl"
        >
          <div className="flex min-w-0 items-center gap-2">
            <span className="flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-amber-400/20 text-amber-300">
              <Pause className="h-3.5 w-3.5" />
            </span>
            <div className="min-w-0">
              <p className="text-[11px] font-bold uppercase tracking-wider text-amber-300">
                Paused
              </p>
              <p className="truncate text-[11px] text-slate-300">
                {state.pausePayload?.message ??
                  'Paused by user input. Resume or cancel.'}
              </p>
            </div>
          </div>
          <div className="flex shrink-0 items-center gap-1.5">
            <button
              type="button"
              onClick={() => void handleCancelPaused()}
              className="rounded-full border border-white/15 bg-white/[0.05] px-3 py-1 text-[11px] font-semibold text-slate-200 transition hover:bg-white/10"
            >
              Cancel
            </button>
            <button
              type="button"
              onClick={() => void handleResume()}
              className="inline-flex items-center gap-1 rounded-full bg-emerald-400 px-3 py-1 text-[11px] font-bold text-slate-950 shadow-[0_0_14px_rgba(52,211,153,0.45)] transition hover:brightness-105"
            >
              <Play className="h-3 w-3 fill-current" />
              Resume
            </button>
          </div>
        </section>
      )}

      {/* High-Stakes Inline Confirmation Pill */}
      {state.approval && (
        <ApprovalBanner
          request={state.approval}
          resolving={state.resolvingApproval}
          onResolve={(approved) => void handleApproval(approved)}
        />
      )}

      {/* Main Bottom-Center Floating Pill */}
      <div
        style={{
          opacity: pillOpacity,
          boxShadow: isRunning
            ? `0 18px 50px rgba(0, 0, 0, 0.7), 0 0 36px ${accent.glowRgba}`
            : `0 16px 44px rgba(0, 0, 0, 0.65), 0 0 24px ${accent.glowRgba}`,
        }}
        className={`skydive-glass relative w-full max-w-[648px] overflow-hidden rounded-[22px] px-3 py-2 text-slate-100 ${
          isRunning ? 'skydive-running' : ''
        }`}
      >
        <div
          style={{
            background: `linear-gradient(90deg, transparent, ${accent.hex}b3, transparent)`,
          }}
          className="pointer-events-none absolute inset-x-8 top-0 h-px"
        />

        {/* Row 1: Drag, Live Status, Active Provider, Mode Toggle, Controls */}
        <div className="flex items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-1.5">
            <div
              data-tauri-drag-region
              title="Drag Skydive HUD"
              className="group flex cursor-grab items-center gap-1.5 rounded-full py-0.5 pl-0.5 pr-1.5 text-slate-400 transition hover:bg-white/5 active:cursor-grabbing"
            >
              <GripHorizontal className="pointer-events-none h-3.5 w-3.5 text-slate-500 transition group-hover:text-cyan-300" />
              <span
                style={{
                  backgroundColor: accent.hex,
                  boxShadow: `0 0 12px ${accent.hex}`,
                }}
                className="pointer-events-none flex h-5 w-5 items-center justify-center rounded-full text-slate-950"
              >
                <ArrowDown className="h-3 w-3" strokeWidth={3} />
              </span>
            </div>

            {/* 5-State Live Status Badge */}
            <span
              data-testid="hud-status-badge"
              className={`inline-flex shrink-0 items-center gap-1.5 rounded-full border px-2 py-0.5 text-[10px] font-bold tracking-wide uppercase ${statusCfg.badgeClass}`}
            >
              <span
                className={`h-1.5 w-1.5 rounded-full ${statusCfg.dotClass}`}
              />
              {statusCfg.label}
            </span>

            {/* Active Provider & Model Badge */}
            <span
              data-testid="hud-provider-badge"
              title={
                state.activeProvider
                  ? `${state.activeProvider.label} · ${state.activeProvider.model}`
                  : 'No provider connected'
              }
              className={`inline-flex max-w-[165px] shrink-0 items-center gap-1 truncate rounded-full border px-2 py-0.5 font-mono text-[10px] ${
                state.activeProvider?.failoverActive
                  ? 'border-amber-400/45 bg-amber-500/15 text-amber-200'
                  : 'border-white/10 bg-white/[0.05] text-slate-200'
              }`}
            >
              <span className="font-semibold">
                {state.activeProvider?.label ?? 'No AI'}
              </span>
              {state.activeProvider?.model && !compact && (
                <span className="truncate text-slate-400">
                  · {state.activeProvider.model}
                </span>
              )}
            </span>
          </div>

          <div className="flex shrink-0 items-center gap-1.5">
            {!compact && (
              <>
                <OllamaIndicator onClick={() => void handleOpenSettings()} />
                <ModeIndicator compact />
              </>
            )}

            {/* Teach / Act Mode Toggle */}
            <div className="flex rounded-full border border-white/10 bg-white/[0.04] p-0.5 text-[10px] font-semibold">
              <button
                type="button"
                aria-pressed={state.mode === 'guide'}
                onClick={() => handleModeChange('guide')}
                className={`flex items-center gap-1 rounded-full px-2 py-0.5 transition ${
                  state.mode === 'guide'
                    ? `${accent.softBgClass} ${accent.textClass} border ${accent.borderClass}`
                    : 'text-slate-400 hover:text-slate-200'
                }`}
              >
                <Sparkles className="h-2.5 w-2.5" />
                Teach
              </button>
              <button
                type="button"
                aria-pressed={state.mode === 'act'}
                onClick={() => handleModeChange('act')}
                className={`flex items-center gap-1 rounded-full px-2 py-0.5 transition ${
                  state.mode === 'act'
                    ? 'border border-violet-400/40 bg-violet-500/25 text-violet-100'
                    : 'text-slate-400 hover:text-slate-200'
                }`}
              >
                <MousePointerClick className="h-2.5 w-2.5" />
                Act
              </button>
            </div>

            {/* Open Workspace / Settings Gear */}
            <button
              type="button"
              title="Open Workspace & Settings"
              aria-label="Open Workspace Settings"
              onClick={() => void handleOpenSettings()}
              className="flex h-6 w-6 items-center justify-center rounded-full border border-white/10 bg-white/[0.04] text-slate-300 transition hover:border-white/25 hover:text-white"
            >
              <Settings className="h-3.5 w-3.5" />
            </button>

            {/* Red Emergency Stop Button */}
            <button
              type="button"
              title="Emergency Stop (Esc × 2)"
              aria-label="Emergency Stop"
              onClick={() => void handleStop()}
              className="flex h-6 items-center gap-1 rounded-full border border-rose-500/60 bg-rose-600 px-2 text-[10px] font-bold text-white shadow-[0_0_14px_rgba(225,29,72,0.5)] transition hover:bg-rose-500"
            >
              <Square className="h-2.5 w-2.5 fill-current" />
              Stop
            </button>
          </div>
        </div>

        {/* Row 2: Mic Toggle + Waveform + Quick Prompt Input */}
        <form
          onSubmit={(e) => void handleSubmitPrompt(e)}
          className="mt-1.5 flex min-w-0 items-center gap-1.5"
        >
          <button
            type="button"
            title={
              state.settings.voice.mode === 'continuous_vad'
                ? 'Voice (Continuous VAD)'
                : 'Voice (Push-to-Talk)'
            }
            aria-label={isListening ? 'Stop listening' : 'Start voice input'}
            aria-pressed={isListening}
            onClick={() => void voice.toggleListening()}
            style={
              isListening
                ? {
                    borderColor: accent.hex,
                    boxShadow: `0 0 14px ${accent.glowRgba}`,
                  }
                : undefined
            }
            className={`flex h-7 w-7 shrink-0 items-center justify-center rounded-full border transition ${
              isListening
                ? `${accent.softBgClass} ${accent.textClass}`
                : 'border-white/10 bg-white/[0.05] text-slate-300 hover:border-white/25 hover:text-white'
            }`}
          >
            {isListening ? (
              <Mic className="h-3.5 w-3.5" />
            ) : (
              <MicOff className="h-3.5 w-3.5" />
            )}
          </button>

          <WaveformMeter
            levels={waveformLevels}
            active={isListening}
            accentPreset={state.settings.appearance.accent_preset}
            barCount={12}
          />

          <input
            value={promptInput}
            onChange={(e) => setPromptInput(e.target.value)}
            placeholder={
              isListening
                ? 'Listening… speak your command'
                : isRunning
                  ? 'Type or speak to steer mid-task…'
                  : state.mode === 'guide'
                    ? 'Ask Skydive to point & teach on screen…'
                    : 'Ask Skydive to act on screen…'
            }
            className="min-w-0 flex-1 rounded-full border border-white/10 bg-white/[0.04] px-3 py-1 text-xs text-white placeholder:text-slate-500 focus:border-cyan-300/60 focus:outline-none"
          />

          <button
            type="submit"
            title={isRunning ? 'Steer active task' : 'Run prompt'}
            aria-label="Send prompt"
            disabled={!promptInput.trim()}
            style={{ backgroundColor: accent.hex }}
            className="flex h-7 w-7 shrink-0 items-center justify-center rounded-full text-slate-950 shadow-sm transition hover:brightness-110 disabled:cursor-not-allowed disabled:opacity-35"
          >
            <Send className="h-3.5 w-3.5" />
          </button>
        </form>

        {/* Optional Live Transcript / Step Summary Ticker */}
        {tickerText && (
          <div
            role="status"
            data-testid="hud-ticker"
            className="mt-1 flex items-center gap-1.5 px-1 text-[11px] leading-4"
          >
            {isListening && (
              <span
                style={{ color: accent.hex }}
                className="shrink-0 font-mono text-[9px] font-bold uppercase"
              >
                LIVE
              </span>
            )}
            <span
              className={`truncate ${
                voice.voiceError || state.lastError
                  ? 'text-rose-300'
                  : isListening
                    ? 'text-slate-100'
                    : 'text-slate-300'
              }`}
            >
              {tickerText}
            </span>
          </div>
        )}
      </div>
    </div>
  );
}
