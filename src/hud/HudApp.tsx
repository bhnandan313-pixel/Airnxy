import { useEffect, useState } from 'react';
import type { FormEvent } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { openUrl } from '@tauri-apps/plugin-opener';
import {
  ArrowDown,
  ArrowUpRight,
  Circle,
  Eraser,
  GripHorizontal,
  MousePointerClick,
  RotateCcw,
  Send,
  SlidersHorizontal,
  Sparkles,
  Square,
} from 'lucide-react';
import type {
  AgentEvent,
  AgentMode,
  AgentProviderMode,
  ApprovalRequest,
  CopilotDeviceCode,
  CopilotModel,
  CopilotStatus,
  MouseSpeed,
  OverlayTheme,
  VisionModel,
  VisionSettings,
} from '../types/skydive';
import { ModeIndicator } from '../components/ModeIndicator';
import { ApprovalBanner } from './ApprovalBanner';

const PRESET_ACCENTS = ['#22d3ee', '#34d399', '#f59e0b', '#f43f5e', '#a78bfa'];

export function HudApp() {
  const [prompt, setPrompt] = useState('');
  const [mode, setMode] = useState<AgentMode>('guide');
  const [providerMode, setProviderMode] = useState<AgentProviderMode>(() =>
    window.localStorage.getItem('airnxy-provider-mode') === 'hybrid' ? 'hybrid' : 'copilot_only',
  );
  const [mouseSpeed, setMouseSpeed] = useState<MouseSpeed>('normal');
  const [showSettings, setShowSettings] = useState(false);
  const [agentStatus, setAgentStatus] = useState('');
  const [agentRunning, setAgentRunning] = useState(false);
  const [approval, setApproval] = useState<ApprovalRequest | null>(null);
  const [resolvingApproval, setResolvingApproval] = useState(false);
  const [copilotStatus, setCopilotStatus] = useState<CopilotStatus | null>(null);
  const [copilotModels, setCopilotModels] = useState<CopilotModel[]>([]);
  const [copilotDeviceCode, setCopilotDeviceCode] = useState<CopilotDeviceCode | null>(null);
  const [copilotBusy, setCopilotBusy] = useState(false);
  const [copilotMessage, setCopilotMessage] = useState('');
  const [visionSettings, setVisionSettings] = useState<VisionSettings | null>(null);
  const [visionModels, setVisionModels] = useState<VisionModel[]>([]);
  const [visionApiKey, setVisionApiKey] = useState('');
  const [visionBusy, setVisionBusy] = useState(false);
  const [visionMessage, setVisionMessage] = useState('');
  const [resettingModelCooldowns, setResettingModelCooldowns] = useState(false);
  const [modelCooldownMessage, setModelCooldownMessage] = useState('');
  const [theme, setTheme] = useState<OverlayTheme>({
    accent_color: '#22d3ee',
    text_color: '#f8fafc',
    bg_color: '#090d16',
  });

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;

    listen<AgentEvent>('airnxy://agent-event', ({ payload }) => {
      switch (payload.type) {
        case 'status':
          setAgentRunning(true);
          setAgentStatus(payload.message);
          break;
        case 'approval_required':
          setApproval(payload);
          setAgentStatus('Waiting for your approval');
          break;
        case 'assistant_message':
          setAgentStatus(payload.text);
          break;
        case 'aborted':
          setAgentRunning(false);
          setApproval(null);
          setAgentStatus(`Stopped: ${payload.reason}`);
          break;
        case 'error':
          setAgentRunning(false);
          setApproval(null);
          setAgentStatus(`Error: ${payload.message}`);
          break;
        case 'done':
          setAgentRunning(false);
          setApproval(null);
          setAgentStatus((status) => status || 'Finished');
          break;
        case 'overlay':
        case 'ghost_cursor':
        case 'route_changed':
          // Route telemetry is rendered by ModeIndicator via
          // the dedicated `perception_route_changed` event.
          break;
      }
    })
      .then((stopListening) => {
        if (disposed) {
          stopListening();
        } else {
          unlisten = stopListening;
        }
      })
      .catch((error: unknown) => {
        setAgentStatus(`Failed to listen for agent events: ${String(error)}`);
      });

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    window.localStorage.setItem('airnxy-provider-mode', providerMode);
  }, [providerMode]);

  useEffect(() => {
    if (!showSettings) return;
    let disposed = false;
    invoke<CopilotStatus>('copilot_status')
      .then(async (status) => {
        if (disposed) return;
        setCopilotStatus(status);
        if (status.connected) {
          const models = await invoke<CopilotModel[]>('copilot_list_models');
          if (!disposed) setCopilotModels(models);
        } else {
          setCopilotModels([]);
        }
      })
      .catch((error: unknown) => {
        if (!disposed) setCopilotMessage(`GitHub Copilot settings unavailable: ${String(error)}`);
      });

    if (providerMode === 'hybrid') {
      invoke<VisionSettings>('vision_settings')
        .then(async (settings) => {
          if (disposed) return;
          setVisionSettings(settings);
          if (settings.api_key_configured) {
            const models = await invoke<VisionModel[]>('vision_list_models');
            if (!disposed) setVisionModels(models);
          } else {
            setVisionModels([]);
          }
        })
        .catch((error: unknown) => {
          if (!disposed) setVisionMessage(`Vision settings unavailable: ${String(error)}`);
        });
    }

    return () => {
      disposed = true;
    };
  }, [providerMode, showSettings]);

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    const trimmedPrompt = prompt.trim();
    if (!trimmedPrompt || agentRunning) return;

    setAgentRunning(true);
    setAgentStatus('Starting agent…');
    try {
      await invoke('run_agent_prompt', {
        prompt: trimmedPrompt,
        mode,
        providerMode,
        mouseSpeed,
      });
      setPrompt('');
    } catch (error) {
      setAgentRunning(false);
      setAgentStatus(`Failed to start agent: ${String(error)}`);
    }
  };

  const handleStop = async () => {
    try {
      await invoke('emergency_stop');
      setApproval(null);
      setAgentStatus('Stop requested');
    } catch (error) {
      setAgentStatus(`Failed to stop agent: ${String(error)}`);
    }
  };

  const handleApproval = async (approved: boolean) => {
    if (!approval) return;
    setResolvingApproval(true);
    try {
      const resolved = await invoke<boolean>('resolve_approval', {
        requestId: approval.request_id,
        approved,
      });
      if (resolved) {
        setApproval(null);
        setAgentStatus(approved ? 'Approval granted' : 'Action denied');
      } else {
        setApproval(null);
        setAgentStatus('This approval request is no longer active');
      }
    } catch (error) {
      setAgentStatus(`Failed to resolve approval: ${String(error)}`);
    } finally {
      setResolvingApproval(false);
    }
  };

  const handleQuickArrow = async () => {
    // Pick a varied spot on the desktop so repeated clicks visibly draw new arrows
    const x = 180 + Math.random() * 640;
    const y = 220 + Math.random() * 520;
    await invoke('draw_arrow_note', {
      x,
      y,
      text:
        prompt.trim() ||
        'Skydive can point anywhere on your Windows screen & write live text!',
      theme,
      ttlMs: 14000,
    });
  };

  const handleQuickCircle = async () => {
    const x = 220 + Math.random() * 560;
    const y = 240 + Math.random() * 480;
    await invoke('draw_circle_highlight', {
      x,
      y,
      radiusPx: 52,
      label: 'Click inside this highlight',
      theme,
      ttlMs: 14000,
    });
  };

  const handleClear = async () => {
    await invoke('clear_overlay');
  };

  const handleCopilotConnect = async () => {
    setCopilotBusy(true);
    setCopilotMessage('');
    try {
      const flow = await invoke<CopilotDeviceCode>('copilot_start_login');
      setCopilotDeviceCode(flow);
      try {
        await openUrl(flow.verification_uri);
      } catch (error) {
        setCopilotMessage(`Open this URL in your browser: ${flow.verification_uri} (${String(error)})`);
      }
    } catch (error) {
      setCopilotMessage(`Could not start GitHub sign-in: ${String(error)}`);
    } finally {
      setCopilotBusy(false);
    }
  };

  const handleCopilotCompleteLogin = async () => {
    if (!copilotDeviceCode) return;
    setCopilotBusy(true);
    setCopilotMessage('Waiting for GitHub authorization…');
    try {
      const status = await invoke<CopilotStatus>('copilot_complete_login', {
        deviceCode: copilotDeviceCode.device_code,
        initialIntervalSecs: copilotDeviceCode.interval,
        expiresInSecs: copilotDeviceCode.expires_in,
      });
      setCopilotStatus(status);
      setCopilotDeviceCode(null);
    } catch (error) {
      setCopilotMessage(`GitHub sign-in failed: ${String(error)}`);
      setCopilotBusy(false);
      return;
    }

    try {
      const models = await invoke<CopilotModel[]>('copilot_list_models');
      setCopilotModels(models);
      setCopilotMessage('GitHub Copilot connected.');
    } catch (error) {
      setCopilotMessage(`Connected, but could not load Copilot models: ${String(error)}`);
    } finally {
      setCopilotBusy(false);
    }
  };

  const handleCopilotLogout = async () => {
    setCopilotBusy(true);
    try {
      await invoke('copilot_logout');
      setCopilotStatus((status) =>
        status ? { ...status, connected: false, plan: null, api_base_url: null } : status,
      );
      setCopilotModels([]);
      setCopilotDeviceCode(null);
      setCopilotMessage('GitHub Copilot disconnected.');
    } catch (error) {
      setCopilotMessage(`Could not disconnect GitHub Copilot: ${String(error)}`);
    } finally {
      setCopilotBusy(false);
    }
  };

  const handleCopilotModelChange = async (modelId: string) => {
    try {
      await invoke('copilot_set_model', { modelId });
      setCopilotStatus((status) => (status ? { ...status, selected_model: modelId } : status));
      setCopilotMessage(`Copilot model set to ${modelId}.`);
    } catch (error) {
      setCopilotMessage(`Could not change Copilot model: ${String(error)}`);
    }
  };

  const handleVisionSaveKey = async () => {
    const apiKey = visionApiKey.trim();
    if (!apiKey) {
      setVisionMessage('Enter an OpenRouter API key first.');
      return;
    }

    setVisionBusy(true);
    setVisionMessage('Checking key and loading vision models…');
    try {
      const models = await invoke<VisionModel[]>('vision_save_api_key', { apiKey });
      setVisionModels(models);
      setVisionApiKey('');
      const settings = await invoke<VisionSettings>('vision_settings');
      setVisionSettings(settings);
      setVisionMessage(
        models.length
          ? `Key saved securely. Found ${models.length} vision models.`
          : 'Key saved securely, but OpenRouter listed no vision models.',
      );
    } catch (error) {
      setVisionMessage(`Could not save OpenRouter key: ${String(error)}`);
    } finally {
      setVisionBusy(false);
    }
  };

  const handleVisionReloadModels = async () => {
    setVisionBusy(true);
    try {
      const models = await invoke<VisionModel[]>('vision_list_models');
      setVisionModels(models);
      setVisionMessage(`Loaded ${models.length} vision models.`);
    } catch (error) {
      setVisionMessage(`Could not load vision models: ${String(error)}`);
    } finally {
      setVisionBusy(false);
    }
  };

  const handleVisionModelChange = async (modelId: string) => {
    setVisionBusy(true);
    try {
      await invoke('vision_select_model', { modelId });
      setVisionSettings((settings) =>
        settings ? { ...settings, selected_model: modelId } : settings,
      );
      setVisionMessage(`Vision model set to ${modelId}.`);
    } catch (error) {
      setVisionMessage(`Could not select vision model: ${String(error)}`);
    } finally {
      setVisionBusy(false);
    }
  };

  const handleResetModelCooldowns = async () => {
    setResettingModelCooldowns(true);
    setModelCooldownMessage('');
    try {
      await invoke('reset_model_cooldowns');
      setModelCooldownMessage('Model cooldowns cleared. You can retry now.');
    } catch (error) {
      setModelCooldownMessage(`Could not reset model cooldowns: ${String(error)}`);
    } finally {
      setResettingModelCooldowns(false);
    }
  };

  return (
    <div className="flex h-full w-full flex-col items-center p-2 select-none">
      {/* Main Floating Skydive Pill */}
      <div
        className={`skydive-glass relative w-full max-w-[630px] overflow-hidden rounded-3xl px-3.5 py-2.5 text-slate-100 ${
          agentRunning ? 'skydive-running' : ''
        }`}
      >
        {/* Skydive gradient hairline across the top of the pill */}
        <div className="pointer-events-none absolute inset-x-8 top-0 h-px bg-gradient-to-r from-transparent via-cyan-300/70 to-transparent" />
        <div className="flex items-center gap-2">
          {/* Drag handle (lets you slide the pill anywhere on screen) */}
          <div
            data-tauri-drag-region
            title="Drag Skydive pill"
            className="group flex cursor-grab items-center gap-2 rounded-full py-1 pl-1 pr-2 text-slate-400 transition hover:bg-white/5 active:cursor-grabbing"
          >
            <GripHorizontal className="pointer-events-none h-3.5 w-3.5 text-slate-500 transition group-hover:text-cyan-300" />
            <span className="pointer-events-none flex h-6 w-6 items-center justify-center rounded-full bg-gradient-to-br from-cyan-300 via-sky-400 to-violet-500 shadow-[0_0_16px_rgba(56,189,248,0.55)] ring-1 ring-white/40">
              <ArrowDown className="h-3.5 w-3.5 text-white" strokeWidth={3} />
            </span>
            <span className="skydive-wordmark pointer-events-none text-[12px] font-extrabold tracking-[0.22em]">
              SKYDIVE
            </span>
          </div>

          {/* Guide vs Act Mode Toggle */}
          <div className="flex rounded-full border border-white/10 bg-white/[0.04] p-0.5 text-[11px] font-semibold shadow-inner">
            <button
              type="button"
              onClick={() => setMode('guide')}
              className={`flex items-center gap-1 rounded-full px-2.5 py-1 transition-all ${
                mode === 'guide'
                  ? 'bg-gradient-to-r from-cyan-400/80 to-sky-500/80 text-white shadow-[0_0_14px_rgba(56,189,248,0.5)]'
                  : 'text-slate-400 hover:text-cyan-100'
              }`}
            >
              <Sparkles className="h-3 w-3" />
              Guide
            </button>
            <button
              type="button"
              onClick={() => setMode('act')}
              className={`flex items-center gap-1 rounded-full px-2.5 py-1 transition-all ${
                mode === 'act'
                  ? 'bg-gradient-to-r from-violet-500/80 to-fuchsia-500/80 text-white shadow-[0_0_14px_rgba(167,139,250,0.5)]'
                  : 'text-slate-400 hover:text-violet-100'
              }`}
            >
              <MousePointerClick className="h-3 w-3" />
              Act
            </button>
          </div>

          <ModeIndicator />

          {/* Prompt Bar */}
          <form onSubmit={handleSubmit} className="flex flex-1 items-center gap-1.5">
            <input
              value={prompt}
              onChange={(e) => setPrompt(e.target.value)}
              placeholder={
                mode === 'guide'
                  ? 'Ask Skydive to point & guide on screen…'
                  : 'Ask Skydive to act on your desktop…'
              }
              className="w-full rounded-full border border-white/10 bg-white/[0.04] px-3.5 py-2 text-xs text-white shadow-inner backdrop-blur-md transition placeholder:text-slate-500 focus:border-cyan-300/60 focus:shadow-[0_0_18px_rgba(34,211,238,0.25)] focus:outline-none"
            />
            <button
              type="submit"
              title="Run Skydive agent"
              disabled={agentRunning}
              className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full bg-gradient-to-br from-cyan-300 to-sky-500 text-slate-950 shadow-[0_0_18px_rgba(34,211,238,0.45)] ring-1 ring-white/30 transition hover:scale-105 hover:from-cyan-200 hover:to-sky-400 disabled:cursor-not-allowed disabled:opacity-40 disabled:hover:scale-100"
            >
              <Send className="h-3.5 w-3.5" />
            </button>
            <button
              type="button"
              onClick={handleStop}
              title="Stop agent actions"
              disabled={!agentRunning}
              className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full border border-rose-400/40 bg-rose-500/10 text-rose-300 shadow-[0_0_12px_rgba(244,63,94,0.15)] transition hover:bg-rose-500/25 disabled:cursor-not-allowed disabled:opacity-35"
            >
              <Square className="h-3 w-3 fill-current" />
            </button>
          </form>

          {/* Settings toggle */}
          <button
            type="button"
            onClick={() => setShowSettings((v) => !v)}
            title="Overlay colors & mouse speed"
            className={`rounded-full border p-2 transition ${
              showSettings
                ? 'border-cyan-300/40 bg-cyan-400/15 text-cyan-200 shadow-[0_0_14px_rgba(34,211,238,0.3)]'
                : 'border-white/10 bg-white/[0.04] text-slate-400 hover:text-cyan-100'
            }`}
          >
            <SlidersHorizontal className="h-3.5 w-3.5" />
          </button>
        </div>

        {/* Phase 1 Live Test Strip (tests click-through arrows & circles immediately) */}
        <div className="mt-2 flex items-center justify-between border-t border-white/[0.07] pt-2 text-[11px]">
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={handleQuickArrow}
              className="flex items-center gap-1 rounded-full border border-white/10 bg-white/[0.04] px-2.5 py-1 text-slate-200 backdrop-blur-md transition hover:border-cyan-300/50 hover:text-cyan-200 hover:shadow-[0_0_12px_rgba(34,211,238,0.25)]"
            >
              <ArrowUpRight className="h-3 w-3" />
              Draw Arrow
            </button>
            <button
              type="button"
              onClick={handleQuickCircle}
              className="flex items-center gap-1 rounded-full border border-white/10 bg-white/[0.04] px-2.5 py-1 text-slate-200 backdrop-blur-md transition hover:border-amber-300/50 hover:text-amber-200 hover:shadow-[0_0_12px_rgba(245,158,11,0.25)]"
            >
              <Circle className="h-3 w-3" />
              Draw Circle
            </button>
            <button
              type="button"
              onClick={handleClear}
              className="flex items-center gap-1 rounded-full border border-white/10 bg-white/[0.04] px-2.5 py-1 text-slate-300 backdrop-blur-md transition hover:border-rose-300/50 hover:text-rose-200 hover:shadow-[0_0_12px_rgba(244,63,94,0.25)]"
            >
              <Eraser className="h-3 w-3" />
              Clear
            </button>
          </div>
          <span className="font-mono text-[10px] text-slate-500">
            Ctrl+Space hide/show
          </span>
        </div>
        {agentStatus && (
          <p
            role="status"
            className="mt-1.5 flex max-h-16 items-start gap-1.5 overflow-y-auto whitespace-pre-wrap break-words text-[10px] leading-4 text-cyan-100/70"
          >
            {agentRunning && (
              <span className="mt-1 h-1.5 w-1.5 shrink-0 animate-pulse rounded-full bg-cyan-300 shadow-[0_0_8px_#22d3ee]" />
            )}
            <span className="select-text">{agentStatus}</span>
          </p>
        )}

        {/* Collapsible Settings Drawer (Overlay Colors + Mouse Speed) */}
        {showSettings && (
          <div className="skydive-scroll mt-2 max-h-[calc(100vh-90px)] space-y-2 overflow-y-auto border-t border-white/[0.07] pt-2 text-[11px] text-slate-300">
            <section className="rounded-2xl border border-white/10 bg-white/[0.03] p-2.5 backdrop-blur-md">
              <p className="font-semibold text-slate-100">AI routing</p>
              <div className="mt-1 flex gap-1">
                <button
                  type="button"
                  onClick={() => setProviderMode('copilot_only')}
                  className={`rounded px-2 py-1 ${
                    providerMode === 'copilot_only'
                      ? 'bg-cyan-500/20 text-cyan-300'
                      : 'bg-slate-950 text-slate-400 hover:text-slate-200'
                  }`}
                >
                  Copilot only
                </button>
                <button
                  type="button"
                  onClick={() => setProviderMode('hybrid')}
                  className={`rounded px-2 py-1 ${
                    providerMode === 'hybrid'
                      ? 'bg-cyan-500/20 text-cyan-300'
                      : 'bg-slate-950 text-slate-400 hover:text-slate-200'
                  }`}
                >
                  Hybrid
                </button>
              </div>
              <p className="mt-1 text-[10px] text-slate-500">
                {providerMode === 'copilot_only'
                  ? 'Copilot handles reasoning and screen vision. No OpenRouter requests are made; Copilot must be connected.'
                  : 'Copilot is tried first. OpenRouter vision and reasoning are used only when Copilot fails; fallback models may incur charges.'}
              </p>
              <div className="mt-2 flex items-center justify-between gap-2">
                <span role="status" className="text-[10px] text-slate-400">
                  {modelCooldownMessage}
                </span>
                <button
                  type="button"
                  onClick={handleResetModelCooldowns}
                  disabled={resettingModelCooldowns}
                  className="flex shrink-0 items-center gap-1 rounded border border-slate-700 px-2 py-1 text-slate-300 hover:border-cyan-500/60 hover:text-cyan-300 disabled:opacity-50"
                >
                  <RotateCcw className="h-3 w-3" />
                  {resettingModelCooldowns ? 'Resetting…' : 'Reset Models / Retry'}
                </button>
              </div>
            </section>

            <div className="flex items-center justify-between gap-4">
              <div className="flex items-center gap-2">
                <span className="text-slate-400">Arrow Color</span>
                <div className="flex gap-1.5">
                  {PRESET_ACCENTS.map((hex) => (
                    <button
                      key={hex}
                      type="button"
                      onClick={() => setTheme((t) => ({ ...t, accent_color: hex }))}
                      style={{ backgroundColor: hex }}
                      className={`h-4 w-4 rounded-full border-2 transition ${
                        theme.accent_color === hex
                          ? 'scale-110 border-white'
                          : 'border-transparent opacity-70 hover:opacity-100'
                      }`}
                    />
                  ))}
                </div>
              </div>

              <div className="flex items-center gap-1.5">
                <span className="text-slate-400">Mouse</span>
                {(['slow', 'normal', 'fast'] as MouseSpeed[]).map((spd) => (
                  <button
                    key={spd}
                    type="button"
                    onClick={() => setMouseSpeed(spd)}
                    className={`rounded px-2 py-0.5 capitalize ${
                      mouseSpeed === spd
                        ? 'bg-cyan-500/20 text-cyan-300'
                        : 'bg-slate-900 text-slate-400 hover:text-slate-200'
                    }`}
                  >
                    {spd}
                  </button>
                ))}
              </div>
            </div>

            {providerMode === 'hybrid' && (
              <section className="rounded-2xl border border-white/10 bg-white/[0.03] p-2.5 backdrop-blur-md">
              <div className="flex items-start justify-between gap-2">
                <div>
                  <p className="font-semibold text-slate-100">OpenRouter Vision</p>
                  <p className="text-[10px] text-slate-400">
                    {visionSettings?.api_key_configured
                      ? 'API key configured'
                      : 'Add an OpenRouter key to load vision models.'}
                  </p>
                </div>
                {visionSettings?.api_key_configured && (
                  <button
                    type="button"
                    onClick={handleVisionReloadModels}
                    disabled={visionBusy}
                    className="rounded border border-slate-700 px-2 py-1 text-slate-300 hover:border-cyan-500/60 hover:text-cyan-300 disabled:opacity-50"
                  >
                    Reload models
                  </button>
                )}
              </div>
              <form
                className="mt-2 flex gap-2"
                onSubmit={(event) => {
                  event.preventDefault();
                  void handleVisionSaveKey();
                }}
              >
                <input
                  type="password"
                  autoComplete="new-password"
                  value={visionApiKey}
                  onChange={(event) => setVisionApiKey(event.target.value)}
                  placeholder="OpenRouter API key"
                  aria-label="OpenRouter API key"
                  className="min-w-0 flex-1 rounded border border-slate-700 bg-slate-950 px-2 py-1.5 text-xs text-white placeholder-slate-500 outline-none focus:border-cyan-500/70"
                />
                <button
                  type="submit"
                  disabled={visionBusy || !visionApiKey.trim()}
                  className="shrink-0 rounded bg-cyan-500/15 px-2 py-1 text-cyan-300 hover:bg-cyan-500/25 disabled:opacity-50"
                >
                  {visionBusy ? 'Please wait…' : 'Save key'}
                </button>
              </form>

              {visionSettings?.api_key_configured && (
                <div className="mt-2 flex items-center gap-2">
                  <label htmlFor="vision-model" className="shrink-0 text-slate-400">
                    Vision model
                  </label>
                  <select
                    id="vision-model"
                    value={visionSettings.selected_model ?? ''}
                    onChange={(event) => void handleVisionModelChange(event.target.value)}
                    disabled={visionBusy || visionModels.length === 0}
                    className="min-w-0 flex-1 rounded border border-slate-700 bg-slate-950 px-2 py-1 text-slate-200 disabled:opacity-50"
                  >
                    {visionModels.length === 0 && (
                      <option value="">No vision models loaded</option>
                    )}
                    {visionModels.map((model) => (
                      <option key={model.id} value={model.id}>
                        {model.name || model.id} ({model.is_free ? 'free' : 'paid'})
                      </option>
                    ))}
                  </select>
                </div>
              )}
              <p className="mt-1 text-[10px] text-slate-500">
                The key is stored in your OS credential store. The selected model is tried
                first; configured fallbacks remain enabled and may incur charges.
              </p>
              {visionMessage && (
                <p role="status" className="mt-1 break-words text-[10px] text-slate-400">
                  {visionMessage}
                </p>
              )}
              </section>
            )}

            <section className="rounded-2xl border border-white/10 bg-white/[0.03] p-2.5 backdrop-blur-md">
              <div className="flex items-center justify-between gap-2">
                <div>
                  <p className="font-semibold text-slate-100">GitHub Copilot</p>
                  <p className="text-[10px] text-slate-400">
                    {copilotStatus?.connected
                      ? `Connected${copilotStatus.plan ? ` · ${copilotStatus.plan}` : ''}`
                      : providerMode === 'copilot_only'
                        ? 'Connect GitHub Copilot to run in Copilot-only mode.'
                        : 'Sign in to use Copilot first; OpenRouter is the hybrid fallback.'}
                  </p>
                </div>
                {copilotStatus?.connected ? (
                  <button
                    type="button"
                    onClick={handleCopilotLogout}
                    disabled={copilotBusy}
                    className="rounded border border-slate-700 px-2 py-1 text-slate-300 hover:border-rose-500/60 hover:text-rose-300 disabled:opacity-50"
                  >
                    Disconnect
                  </button>
                ) : (
                  <button
                    type="button"
                    onClick={handleCopilotConnect}
                    disabled={copilotBusy}
                    className="rounded bg-cyan-500/15 px-2 py-1 text-cyan-300 hover:bg-cyan-500/25 disabled:opacity-50"
                  >
                    {copilotBusy ? 'Please wait…' : 'Connect'}
                  </button>
                )}
              </div>

              {copilotDeviceCode && (
                <div className="mt-2 flex flex-wrap items-center gap-2 rounded border border-amber-500/30 bg-amber-500/5 p-2">
                  <span className="text-slate-300">Visit</span>
                  <button
                    type="button"
                    onClick={() => void openUrl(copilotDeviceCode.verification_uri).catch((error: unknown) =>
                      setCopilotMessage(`Could not open browser: ${String(error)}`),
                    )}
                    className="text-cyan-300 underline underline-offset-2"
                  >
                    github.com/login/device
                  </button>
                  <span className="text-slate-300">and enter</span>
                  <code className="rounded bg-slate-950 px-2 py-1 font-bold tracking-widest text-amber-200">
                    {copilotDeviceCode.user_code}
                  </code>
                  <button
                    type="button"
                    onClick={handleCopilotCompleteLogin}
                    disabled={copilotBusy}
                    className="rounded bg-amber-400/15 px-2 py-1 text-amber-200 hover:bg-amber-400/25 disabled:opacity-50"
                  >
                    {copilotBusy ? 'Waiting…' : "I've authorized"}
                  </button>
                </div>
              )}

              {copilotStatus?.connected && (
                <div className="mt-2 flex items-center gap-2">
                  <label htmlFor="copilot-model" className="shrink-0 text-slate-400">
                    Model
                  </label>
                  <select
                    id="copilot-model"
                    value={copilotStatus.selected_model}
                    onChange={(event) => void handleCopilotModelChange(event.target.value)}
                    className="min-w-0 flex-1 rounded border border-slate-700 bg-slate-950 px-2 py-1 text-slate-200"
                  >
                    {copilotModels.length === 0 && (
                      <option value={copilotStatus.selected_model}>
                        {copilotStatus.selected_model}
                      </option>
                    )}
                    {copilotModels.map((model) => (
                      <option key={model.id} value={model.id}>
                        {model.name || model.id}
                      </option>
                    ))}
                  </select>
                </div>
              )}
              {copilotMessage && (
                <p role="status" className="mt-1 break-words text-[10px] text-slate-400">
                  {copilotMessage}
                </p>
              )}
            </section>
          </div>
        )}
      </div>
      {approval && (
        <ApprovalBanner
          request={approval}
          resolving={resolvingApproval}
          onResolve={handleApproval}
        />
      )}
    </div>
  );
}
