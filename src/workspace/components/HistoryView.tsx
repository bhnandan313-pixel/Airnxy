import { BookmarkPlus, Clock, History, RotateCw, Trash2 } from 'lucide-react';
import type { ActionHistoryEntry, ActionHistoryStatus } from '../../types/skydive';
import {
  formatProviderName,
  formatRelativeTimestamp,
} from '../workspaceState';

export interface HistoryViewProps {
  entries: ActionHistoryEntry[];
  loading?: boolean;
  busyId?: string | null;
  onRerun: (id: string) => Promise<void> | void;
  onSaveAsWorkflow: (entry: ActionHistoryEntry) => void;
  onClearHistory: () => Promise<void> | void;
}

const STATUS_BADGE: Record<ActionHistoryStatus, string> = {
  completed: 'border-emerald-500/30 bg-emerald-500/10 text-emerald-300',
  failed: 'border-rose-500/30 bg-rose-500/10 text-rose-300',
  aborted: 'border-amber-500/30 bg-amber-500/10 text-amber-300',
  paused: 'border-cyan-500/30 bg-cyan-500/10 text-cyan-300',
};

export function HistoryView({
  entries,
  loading = false,
  busyId = null,
  onRerun,
  onSaveAsWorkflow,
  onClearHistory,
}: HistoryViewProps) {
  if (loading) {
    return (
      <div className="space-y-3" aria-busy="true">
        {[0, 1, 2].map((idx) => (
          <div key={idx} className="openbot-card h-32 animate-pulse" />
        ))}
      </div>
    );
  }

  return (
    <div className="space-y-4">
      <header className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-lg font-semibold tracking-tight text-slate-100">
            Action History
          </h1>
          <p className="mt-0.5 text-xs text-slate-400">
            Timestamped execution log with per-step provider telemetry, latency,
            and local-only thumbnails.
          </p>
        </div>

        {entries.length > 0 && (
          <button
            type="button"
            onClick={() => void onClearHistory()}
            className="inline-flex items-center gap-1.5 rounded-lg border border-[#1F242E] bg-[#12151B] px-3 py-1.5 text-xs font-medium text-rose-300 transition duration-150 hover:border-rose-500/40 hover:bg-rose-500/10"
          >
            <Trash2 className="h-3.5 w-3.5" />
            Clear History
          </button>
        )}
      </header>

      {entries.length === 0 ? (
        <section className="openbot-card flex flex-col items-center justify-center p-10 text-center">
          <div className="flex h-11 w-11 items-center justify-center rounded-xl border border-[#1F242E] bg-[#0B0D10] text-slate-400">
            <History className="h-5 w-5" />
          </div>
          <h2 className="mt-3 text-sm font-semibold text-slate-200">
            No action runs yet
          </h2>
          <p className="mt-1 max-w-sm text-xs text-slate-400">
            Commands executed via the floating HUD or Command Center will appear
            here with provider, model, latency, and one-click re-run.
          </p>
        </section>
      ) : (
        <div className="space-y-3">
          {entries.map((entry) => {
            const isBusy = busyId === entry.id;
            return (
              <article
                key={entry.id}
                data-history-entry={entry.id}
                className="openbot-card p-4 transition duration-150"
              >
                <div className="flex flex-wrap items-start justify-between gap-3">
                  <div className="min-w-0 flex-1 space-y-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span
                        className={`rounded-md border px-2 py-0.5 font-mono text-[11px] font-semibold capitalize ${STATUS_BADGE[entry.status]}`}
                      >
                        {entry.status}
                      </span>
                      <span className="rounded-md border border-[#1F242E] bg-[#0B0D10] px-2 py-0.5 font-mono text-[11px] uppercase text-slate-300">
                        {entry.mode}
                      </span>
                      <span className="inline-flex items-center gap-1 font-mono text-[11px] text-slate-400">
                        <Clock className="h-3 w-3" />
                        {formatRelativeTimestamp(entry.created_at_ms)}
                      </span>
                      <span className="font-mono text-[11px] text-cyan-300">
                        {entry.total_latency_ms} ms
                      </span>
                    </div>

                    <h2 className="text-sm font-semibold text-slate-100">
                      {entry.prompt}
                    </h2>

                    {entry.final_message && (
                      <p className="text-xs text-slate-400">
                        {entry.final_message}
                      </p>
                    )}
                  </div>

                  <div className="flex shrink-0 items-center gap-2">
                    <button
                      type="button"
                      onClick={() => onSaveAsWorkflow(entry)}
                      className="inline-flex items-center gap-1.5 rounded-lg border border-[#1F242E] bg-[#0B0D10] px-2.5 py-1.5 text-xs font-medium text-slate-200 transition duration-150 hover:border-cyan-400/50 hover:text-cyan-200"
                    >
                      <BookmarkPlus className="h-3.5 w-3.5" />
                      Save as Workflow
                    </button>
                    <button
                      type="button"
                      disabled={isBusy}
                      onClick={() => void onRerun(entry.id)}
                      className="inline-flex items-center gap-1.5 rounded-lg bg-cyan-500/15 px-3 py-1.5 text-xs font-semibold text-cyan-300 transition duration-150 hover:bg-cyan-500/25 disabled:opacity-50"
                    >
                      <RotateCw className="h-3.5 w-3.5" />
                      {isBusy ? 'Starting…' : 'Re-run'}
                    </button>
                  </div>
                </div>

                {/* Per-Step Telemetry */}
                {entry.steps.length > 0 && (
                  <ol className="mt-3 space-y-2 border-t border-[#1F242E] pt-3">
                    {entry.steps.map((step) => (
                      <li
                        key={`${entry.id}-${step.step_index}`}
                        className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-[#1F242E] bg-[#0B0D10] px-3 py-2"
                      >
                        <div className="flex min-w-0 flex-1 items-center gap-3">
                          <span className="font-mono text-[11px] font-semibold text-slate-500">
                            #{step.step_index}
                          </span>

                          {step.thumbnail_data_url && (
                            <img
                              src={step.thumbnail_data_url}
                              alt={`Step ${step.step_index} local screenshot thumbnail`}
                              className="h-10 w-16 shrink-0 rounded border border-[#1F242E] object-cover"
                            />
                          )}

                          <div className="min-w-0">
                            <p className="truncate text-xs font-medium text-slate-200">
                              {step.summary || step.tool_name}
                            </p>
                            <div className="mt-0.5 flex flex-wrap items-center gap-1.5 font-mono text-[10px] text-slate-400">
                              <span className="rounded bg-[#12151B] px-1.5 py-0.5 text-cyan-300">
                                {formatProviderName(step.provider)}
                              </span>
                              <span className="rounded bg-[#12151B] px-1.5 py-0.5 text-slate-300">
                                {step.model}
                              </span>
                              <span>{step.tool_name}</span>
                            </div>
                          </div>
                        </div>

                        <div className="flex shrink-0 items-center gap-2 font-mono text-[11px]">
                          <span className="text-slate-300">
                            {step.latency_ms} ms
                          </span>
                          <span
                            className={`h-2 w-2 rounded-full ${
                              step.ok ? 'bg-emerald-400' : 'bg-rose-500'
                            }`}
                            title={step.ok ? 'Succeeded' : 'Failed'}
                          />
                        </div>
                      </li>
                    ))}
                  </ol>
                )}
              </article>
            );
          })}
        </div>
      )}
    </div>
  );
}
