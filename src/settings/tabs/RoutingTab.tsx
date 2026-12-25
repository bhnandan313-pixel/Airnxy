import { useState } from 'react';
import {
  ArrowDown,
  ArrowUp,
  GripVertical,
  RotateCcw,
  ShieldAlert,
} from 'lucide-react';
import type { ProviderKind, ProvidersSnapshot } from '../../types/skydive';
import {
  clampMaxRetries,
  clampTimeoutSecs,
  moveProviderByOffset,
  reorderProvidersByIndex,
  sortProvidersByPriority,
} from '../settingsState';

export interface RoutingTabProps {
  snapshot: ProvidersSnapshot | null;
  busy?: boolean;
  onReorderProviders: (orderedKinds: ProviderKind[]) => Promise<void> | void;
  onSetRoutingConfig: (config: {
    allowPaidFallback: boolean;
    autoFailover: boolean;
    requestTimeoutSecs: number;
    maxRetries: number;
  }) => Promise<void> | void;
  onResetCooldowns: () => Promise<void> | void;
}

export function RoutingTab({
  snapshot,
  busy = false,
  onReorderProviders,
  onSetRoutingConfig,
  onResetCooldowns,
}: RoutingTabProps) {
  const [dragIndex, setDragIndex] = useState<number | null>(null);
  const [dragOverIndex, setDragOverIndex] = useState<number | null>(null);

  if (!snapshot) {
    return (
      <div className="space-y-3" aria-busy="true">
        <div className="openbot-card h-40 animate-pulse" />
        <div className="openbot-card h-56 animate-pulse" />
      </div>
    );
  }

  const ordered = sortProvidersByPriority(snapshot.providers);

  const commitReorder = (nextList: typeof ordered) => {
    void onReorderProviders(nextList.map((p) => p.id));
  };

  const commitRouting = (patch: {
    allowPaidFallback?: boolean;
    autoFailover?: boolean;
    requestTimeoutSecs?: number;
    maxRetries?: number;
  }) => {
    void onSetRoutingConfig({
      allowPaidFallback:
        patch.allowPaidFallback ?? snapshot.allow_paid_fallback,
      autoFailover: patch.autoFailover ?? snapshot.auto_failover,
      requestTimeoutSecs: clampTimeoutSecs(
        patch.requestTimeoutSecs ?? snapshot.request_timeout_secs,
      ),
      maxRetries: clampMaxRetries(patch.maxRetries ?? snapshot.max_retries),
    });
  };

  return (
    <div className="space-y-4">
      {/* Failover Parameters Card */}
      <section className="openbot-card p-4">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div>
            <h3 className="text-sm font-semibold text-slate-100">
              Failover & Retry Policy
            </h3>
            <p className="mt-0.5 text-xs text-slate-400">
              Automatically fails over on request timeout, HTTP 429, 5xx, or
              disconnect errors.
            </p>
          </div>
          <button
            type="button"
            disabled={busy}
            onClick={() => void onResetCooldowns()}
            className="inline-flex items-center gap-1.5 rounded-lg border border-[#1F242E] bg-[#0B0D10] px-3 py-1.5 text-xs font-medium text-cyan-300 transition duration-150 hover:border-cyan-400/50 hover:bg-cyan-500/10 disabled:opacity-50"
          >
            <RotateCcw className="h-3.5 w-3.5" />
            Reset Cooldowns
          </button>
        </div>

        <div className="mt-4 grid grid-cols-1 gap-4 md:grid-cols-2">
          {/* Request Timeout Slider */}
          <label className="flex flex-col gap-2 rounded-lg border border-[#1F242E] bg-[#0B0D10] p-3">
            <div className="flex items-center justify-between text-xs">
              <span className="font-medium text-slate-200">
                Request Timeout
              </span>
              <span className="font-mono font-semibold text-cyan-300">
                {snapshot.request_timeout_secs}s
              </span>
            </div>
            <input
              type="range"
              min={3}
              max={60}
              step={1}
              value={snapshot.request_timeout_secs}
              disabled={busy}
              aria-label="Request timeout seconds"
              onChange={(e) =>
                commitRouting({
                  requestTimeoutSecs: Number(e.target.value),
                })
              }
              className="w-full accent-cyan-400"
            />
            <div className="flex justify-between font-mono text-[10px] text-slate-500">
              <span>3s</span>
              <span>12s default</span>
              <span>60s</span>
            </div>
          </label>

          {/* Max Retries Selector */}
          <div className="flex flex-col justify-between gap-2 rounded-lg border border-[#1F242E] bg-[#0B0D10] p-3">
            <div className="flex items-center justify-between text-xs">
              <span className="font-medium text-slate-200">
                Retries Before Failover
              </span>
              <span className="font-mono font-semibold text-cyan-300">
                {snapshot.max_retries}
              </span>
            </div>
            <div className="grid grid-cols-4 gap-1.5">
              {[0, 1, 2, 3].map((count) => (
                <button
                  key={count}
                  type="button"
                  disabled={busy}
                  onClick={() => commitRouting({ maxRetries: count })}
                  className={`rounded-md border py-1.5 font-mono text-xs font-semibold transition duration-150 ${
                    snapshot.max_retries === count
                      ? 'border-cyan-400/60 bg-cyan-500/15 text-cyan-200'
                      : 'border-[#1F242E] bg-[#12151B] text-slate-400 hover:text-slate-200'
                  }`}
                >
                  {count}
                </button>
              ))}
            </div>
          </div>
        </div>

        {/* Boolean Failover Toggles */}
        <div className="mt-4 flex flex-col gap-2.5 border-t border-[#1F242E] pt-3.5 text-xs">
          <label className="flex cursor-pointer items-center justify-between gap-3 rounded-lg border border-[#1F242E] bg-[#0B0D10] px-3 py-2.5">
            <div>
              <p className="font-medium text-slate-200">Auto-Failover</p>
              <p className="text-[11px] text-slate-400">
                Cascade automatically to the next healthy provider when primary
                fails.
              </p>
            </div>
            <input
              type="checkbox"
              checked={snapshot.auto_failover}
              disabled={busy}
              aria-label="Auto-failover toggle"
              onChange={(e) =>
                commitRouting({ autoFailover: e.target.checked })
              }
              className="h-4 w-4 accent-cyan-400"
            />
          </label>

          <label className="flex cursor-pointer items-center justify-between gap-3 rounded-lg border border-[#1F242E] bg-[#0B0D10] px-3 py-2.5">
            <div className="flex items-start gap-2">
              <ShieldAlert className="mt-0.5 h-3.5 w-3.5 shrink-0 text-amber-400" />
              <div>
                <p className="font-medium text-slate-200">
                  Allow Paid OpenRouter Fallback
                </p>
                <p className="text-[11px] text-slate-400">
                  Permit paid OpenRouter models when free-tier routes are rate
                  limited.
                </p>
              </div>
            </div>
            <input
              type="checkbox"
              checked={snapshot.allow_paid_fallback}
              disabled={busy}
              aria-label="Allow paid OpenRouter fallback"
              onChange={(e) =>
                commitRouting({ allowPaidFallback: e.target.checked })
              }
              className="h-4 w-4 accent-cyan-400"
            />
          </label>
        </div>
      </section>

      {/* Priority Order List (Drag-and-Drop + Up/Down) */}
      <section className="openbot-card p-4">
        <div className="mb-3">
          <h3 className="text-sm font-semibold text-slate-100">
            Provider Priority Order
          </h3>
          <p className="mt-0.5 text-xs text-slate-400">
            Drag rows or use Up / Down controls to set Primary (#1) and Fallback
            cascade order.
          </p>
        </div>

        <ul className="space-y-2" aria-label="Provider priority list">
          {ordered.map((cfg, idx) => {
            const isDragging = dragIndex === idx;
            const isDropTarget = dragOverIndex === idx && dragIndex !== idx;
            return (
              <li
                key={cfg.id}
                draggable={!busy}
                onDragStart={() => setDragIndex(idx)}
                onDragOver={(e) => {
                  e.preventDefault();
                  setDragOverIndex(idx);
                }}
                onDragLeave={() => {
                  if (dragOverIndex === idx) setDragOverIndex(null);
                }}
                onDrop={(e) => {
                  e.preventDefault();
                  if (dragIndex !== null && dragIndex !== idx) {
                    commitReorder(
                      reorderProvidersByIndex(ordered, dragIndex, idx),
                    );
                  }
                  setDragIndex(null);
                  setDragOverIndex(null);
                }}
                onDragEnd={() => {
                  setDragIndex(null);
                  setDragOverIndex(null);
                }}
                className={`flex items-center justify-between gap-3 rounded-lg border px-3 py-2.5 transition duration-150 ${
                  isDropTarget
                    ? 'border-cyan-400 bg-cyan-500/10'
                    : isDragging
                      ? 'border-cyan-500/40 bg-[#0E1117] opacity-60'
                      : 'border-[#1F242E] bg-[#0B0D10]'
                }`}
              >
                <div className="flex min-w-0 items-center gap-3">
                  <GripVertical className="h-4 w-4 shrink-0 cursor-grab text-slate-500" />
                  <span
                    className={`rounded-md px-2 py-0.5 font-mono text-[11px] font-semibold ${
                      idx === 0
                        ? 'bg-cyan-500/15 text-cyan-300'
                        : 'bg-[#12151B] text-slate-400'
                    }`}
                  >
                    {idx === 0 ? '#1 Primary' : `#${idx + 1} Fallback`}
                  </span>
                  <div className="min-w-0">
                    <p className="truncate text-xs font-semibold text-slate-100">
                      {cfg.label}
                    </p>
                    <p className="truncate font-mono text-[11px] text-slate-400">
                      {cfg.selected_model} ·{' '}
                      {cfg.enabled ? 'Enabled' : 'Disabled'} ·{' '}
                      {cfg.connected ? 'Connected' : 'Standby'}
                    </p>
                  </div>
                </div>

                <div className="flex shrink-0 items-center gap-1">
                  <button
                    type="button"
                    aria-label={`Move ${cfg.label} up`}
                    disabled={busy || idx === 0}
                    onClick={() =>
                      commitReorder(moveProviderByOffset(ordered, cfg.id, -1))
                    }
                    className="rounded-md border border-[#1F242E] bg-[#12151B] p-1.5 text-slate-300 transition duration-150 hover:border-cyan-400/50 hover:text-cyan-200 disabled:opacity-30"
                  >
                    <ArrowUp className="h-3.5 w-3.5" />
                  </button>
                  <button
                    type="button"
                    aria-label={`Move ${cfg.label} down`}
                    disabled={busy || idx === ordered.length - 1}
                    onClick={() =>
                      commitReorder(moveProviderByOffset(ordered, cfg.id, 1))
                    }
                    className="rounded-md border border-[#1F242E] bg-[#12151B] p-1.5 text-slate-300 transition duration-150 hover:border-cyan-400/50 hover:text-cyan-200 disabled:opacity-30"
                  >
                    <ArrowDown className="h-3.5 w-3.5" />
                  </button>
                </div>
              </li>
            );
          })}
        </ul>
      </section>
    </div>
  );
}
