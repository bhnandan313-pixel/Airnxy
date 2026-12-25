import { useEffect, useState } from 'react';
import type { FormEvent } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import {
  ArrowDown,
  ArrowUpRight,
  Circle,
  Eraser,
  GripHorizontal,
  MousePointerClick,
  Send,
  SlidersHorizontal,
  Sparkles,
  Square,
} from 'lucide-react';
import type {
  AgentEvent,
  AgentMode,
  ApprovalRequest,
  MouseSpeed,
  OverlayTheme,
} from '../types/skydive';
import { ApprovalBanner } from './components/ApprovalBanner';
import { ModeIndicator } from './components/ModeIndicator';
import { OllamaIndicator } from './components/OllamaIndicator';
import { ProvidersPanel } from './components/ProvidersPanel';

const PRESET_ACCENTS = ['#22d3ee', '#34d399', '#f59e0b', '#f43f5e', '#a78bfa'];

export function HudApp() {
  const [prompt, setPrompt] = useState('');
  const [mode, setMode] = useState<AgentMode>('guide');
  const [mouseSpeed, setMouseSpeed] = useState<MouseSpeed>('normal');
  const [showSettings, setShowSettings] = useState(false);
  const [agentStatus, setAgentStatus] = useState('');
  const [agentRunning, setAgentRunning] = useState(false);
  const [approval, setApproval] = useState<ApprovalRequest | null>(null);
  const [resolvingApproval, setResolvingApproval] = useState(false);
  const [theme, setTheme] = useState<OverlayTheme>({
    accent_color: '#22d3ee',
    text_color: '#f8fafc',
    bg_color: '#090d16',
  });

  useEffect(() => {
    let disposed = false;

    const agentUnlisten = listen<AgentEvent>(
      'airnxy://agent-event',
      ({ payload }) => {
        if (disposed) return;
        switch (payload.type) {
          case 'status':
            setAgentRunning(true);
            setAgentStatus(payload.message);
            break;
          case 'approval_required':
            setApproval({
              request_id: payload.request_id,
              action_summary: payload.action_summary,
              reason: payload.reason,
              risk_level: payload.risk_level,
              norm_x: payload.norm_x,
              norm_y: payload.norm_y,
            });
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
            setAgentStatus((prev) => prev || 'Finished');
            break;
          case 'ghost_cursor':
          case 'route_changed':
            break;
        }
      },
    );

    const ksUnlisten = listen<string>('airnxy://killswitch', ({ payload }) => {
      if (disposed) return;
      setAgentRunning(false);
      setApproval(null);
      setAgentStatus(`Emergency stop (${payload})`);
    });

    return () => {
      disposed = true;
      void agentUnlisten.then((fn) => fn());
      void ksUnlisten.then((fn) => fn());
    };
  }, []);

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    const trimmed = prompt.trim();
    if (!trimmed || agentRunning) return;

    setAgentRunning(true);
    setAgentStatus('Starting agent…');
    try {
      await invoke('run_agent_prompt', {
        prompt: trimmed,
        mode,
        mouseSpeed,
      });
      setPrompt('');
    } catch (err) {
      setAgentRunning(false);
      setAgentStatus(`Failed to start agent: ${String(err)}`);
    }
  };

  const handleStop = async () => {
    try {
      await invoke('emergency_stop');
      setApproval(null);
      setAgentRunning(false);
      setAgentStatus('Stop requested');
    } catch (err) {
      setAgentStatus(`Failed to stop agent: ${String(err)}`);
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
      setApproval(null);
      setAgentStatus(
        resolved
          ? approved
            ? 'Approval granted'
            : 'Action denied'
          : 'This approval request is no longer active',
      );
    } catch (err) {
      setAgentStatus(`Failed to resolve approval: ${String(err)}`);
    } finally {
      setResolvingApproval(false);
    }
  };

  const handleQuickArrow = async () => {
    const x = 180 + Math.random() * 640;
    const y = 220 + Math.random() * 520;
    await invoke('draw_arrow_note', {
      x,
      y,
      text:
        prompt.trim() ||
        'Skydive points anywhere on your Windows screen with DPI-safe click-through callouts!',
      theme,
      ttlMs: 12000,
    });
  };

  const handleQuickCircle = async () => {
    const x = 220 + Math.random() * 560;
    const y = 240 + Math.random() * 480;
    await invoke('draw_circle_highlight', {
      x,
      y,
      radiusPx: 52,
      label: 'Click right through this highlight',
      theme,
      ttlMs: 12000,
    });
  };

  const handleClear = async () => {
    await invoke('clear_overlay');
  };

  return (
    <div className="flex h-full w-full flex-col items-center p-2 select-none">
      <div
        className={`skydive-glass relative w-full max-w-[640px] overflow-hidden rounded-3xl px-3.5 py-2.5 text-slate-100 ${
          agentRunning ? 'skydive-running' : ''
        }`}
      >
        <div className="pointer-events-none absolute inset-x-8 top-0 h-px bg-gradient-to-r from-transparent via-cyan-300/70 to-transparent" />

        {/* Header Bar */}
        <div className="flex items-center justify-between gap-2">
          <div
            data-tauri-drag-region
            title="Drag Skydive HUD"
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

          {/* Guide / Act Toggle */}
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

          <div className="flex items-center gap-1.5">
            <OllamaIndicator onClick={() => setShowSettings((v) => !v)} />
            <ModeIndicator compact />
          </div>

          <button
            type="button"
            onClick={() => setShowSettings((v) => !v)}
            title="AI Providers & Overlay Settings"
            className={`rounded-full border p-2 transition ${
              showSettings
                ? 'border-cyan-300/40 bg-cyan-400/15 text-cyan-200 shadow-[0_0_14px_rgba(34,211,238,0.3)]'
                : 'border-white/10 bg-white/[0.04] text-slate-400 hover:text-cyan-100'
            }`}
          >
            <SlidersHorizontal className="h-3.5 w-3.5" />
          </button>
        </div>

        {/* Prompt Input */}
        <form
          onSubmit={(e) => void handleSubmit(e)}
          className="mt-2 flex min-w-0 items-center gap-1.5"
        >
          <input
            value={prompt}
            onChange={(e) => setPrompt(e.target.value)}
            placeholder={
              mode === 'guide'
                ? 'Ask Skydive to point & guide on screen…'
                : 'Ask Skydive to act across browser & desktop…'
            }
            className="min-w-0 flex-1 rounded-full border border-white/10 bg-white/[0.04] px-3.5 py-2 text-xs text-white shadow-inner backdrop-blur-md transition placeholder:text-slate-500 focus:border-cyan-300/60 focus:shadow-[0_0_18px_rgba(34,211,238,0.25)] focus:outline-none"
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
            onClick={() => void handleStop()}
            title="Emergency stop (Esc × 2)"
            disabled={!agentRunning}
            className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full border border-rose-400/40 bg-rose-500/10 text-rose-300 shadow-[0_0_12px_rgba(244,63,94,0.15)] transition hover:bg-rose-500/25 disabled:cursor-not-allowed disabled:opacity-35"
          >
            <Square className="h-3 w-3 fill-current" />
          </button>
        </form>

        {/* Tactical Overlay Quick Strip */}
        <div className="mt-2 flex items-center justify-between border-t border-white/[0.07] pt-2 text-[11px]">
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={() => void handleQuickArrow()}
              className="flex items-center gap-1 rounded-full border border-white/10 bg-white/[0.04] px-2.5 py-1 text-slate-200 backdrop-blur-md transition hover:border-cyan-300/50 hover:text-cyan-200 hover:shadow-[0_0_12px_rgba(34,211,238,0.25)]"
            >
              <ArrowUpRight className="h-3 w-3" />
              Draw Arrow
            </button>
            <button
              type="button"
              onClick={() => void handleQuickCircle()}
              className="flex items-center gap-1 rounded-full border border-white/10 bg-white/[0.04] px-2.5 py-1 text-slate-200 backdrop-blur-md transition hover:border-amber-300/50 hover:text-amber-200 hover:shadow-[0_0_12px_rgba(245,158,11,0.25)]"
            >
              <Circle className="h-3 w-3" />
              Draw Circle
            </button>
            <button
              type="button"
              onClick={() => void handleClear()}
              className="flex items-center gap-1 rounded-full border border-white/10 bg-white/[0.04] px-2.5 py-1 text-slate-300 backdrop-blur-md transition hover:border-rose-300/50 hover:text-rose-200 hover:shadow-[0_0_12px_rgba(244,63,94,0.25)]"
            >
              <Eraser className="h-3 w-3" />
              Clear
            </button>
          </div>
          <span className="font-mono text-[10px] text-slate-500">
            Ctrl+Space hide · Esc×2 abort
          </span>
        </div>

        {agentStatus && (
          <p
            role="status"
            className="mt-1.5 flex max-h-20 items-start gap-1.5 overflow-y-auto whitespace-pre-wrap break-words text-[11px] leading-4 text-cyan-100/80"
          >
            {agentRunning && (
              <span className="mt-1 h-1.5 w-1.5 shrink-0 animate-pulse rounded-full bg-cyan-300 shadow-[0_0_8px_#22d3ee]" />
            )}
            <span className="select-text">{agentStatus}</span>
          </p>
        )}

        {/* Settings Drawer */}
        {showSettings && (
          <div className="skydive-scroll mt-2 max-h-[340px] space-y-2.5 overflow-y-auto border-t border-white/[0.07] pt-2.5 pr-1 text-[11px] text-slate-300">
            <div className="flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-white/10 bg-white/[0.03] px-3 py-2">
              <div className="flex items-center gap-2">
                <span className="text-slate-400">Overlay Accent</span>
                <div className="flex gap-1.5">
                  {PRESET_ACCENTS.map((hex) => (
                    <button
                      key={hex}
                      type="button"
                      aria-label={`Select accent ${hex}`}
                      onClick={() =>
                        setTheme((t) => ({ ...t, accent_color: hex }))
                      }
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
                <span className="text-slate-400">Cursor Speed</span>
                {(['slow', 'normal', 'fast'] as MouseSpeed[]).map((spd) => (
                  <button
                    key={spd}
                    type="button"
                    onClick={() => setMouseSpeed(spd)}
                    className={`rounded-full px-2.5 py-0.5 capitalize transition ${
                      mouseSpeed === spd
                        ? 'bg-cyan-500/20 text-cyan-200 ring-1 ring-cyan-400/40'
                        : 'bg-slate-900 text-slate-400 hover:text-slate-200'
                    }`}
                  >
                    {spd}
                  </button>
                ))}
              </div>
            </div>

            <ProvidersPanel />
          </div>
        )}
      </div>

      {approval && (
        <ApprovalBanner
          request={approval}
          resolving={resolvingApproval}
          onResolve={(approved) => void handleApproval(approved)}
        />
      )}
    </div>
  );
}
