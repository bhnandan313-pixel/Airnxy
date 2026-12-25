import { useEffect, useState } from 'react';
import type { FormEvent } from 'react';
import {
  Edit3,
  Layers,
  MousePointerClick,
  Play,
  Plus,
  Sparkles,
  Trash2,
} from 'lucide-react';
import type { AgentMode, SavedWorkflow } from '../../types/skydive';
import { createEmptyWorkflowDraft } from '../workspaceState';

export interface WorkflowsViewProps {
  workflows: SavedWorkflow[];
  loading?: boolean;
  busy?: boolean;
  draftFromHistory?: SavedWorkflow | null;
  onSaveWorkflow: (workflow: SavedWorkflow) => Promise<void> | void;
  onDeleteWorkflow: (id: string) => Promise<void> | void;
  onRunWorkflow: (workflow: SavedWorkflow) => Promise<void> | void;
  onClearDraft?: () => void;
}

export function WorkflowsView({
  workflows,
  loading = false,
  busy = false,
  draftFromHistory = null,
  onSaveWorkflow,
  onDeleteWorkflow,
  onRunWorkflow,
  onClearDraft,
}: WorkflowsViewProps) {
  const [editing, setEditing] = useState<SavedWorkflow | null>(
    draftFromHistory,
  );
  const [validationError, setValidationError] = useState('');

  useEffect(() => {
    if (draftFromHistory) {
      setEditing(draftFromHistory);
      setValidationError('');
    }
  }, [draftFromHistory]);

  if (loading) {
    return (
      <div className="space-y-3" aria-busy="true">
        {[0, 1].map((idx) => (
          <div key={idx} className="openbot-card h-28 animate-pulse" />
        ))}
      </div>
    );
  }

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (!editing) return;
    if (!editing.name.trim()) {
      setValidationError('Workflow name is required.');
      return;
    }
    if (!editing.prompt.trim()) {
      setValidationError('Workflow prompt is required.');
      return;
    }
    setValidationError('');
    await onSaveWorkflow({
      ...editing,
      name: editing.name.trim(),
      description: editing.description.trim(),
      prompt: editing.prompt.trim(),
    });
    setEditing(null);
    onClearDraft?.();
  };

  return (
    <div className="space-y-4">
      <header className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-lg font-semibold tracking-tight text-slate-100">
            Saved Workflows & Macros
          </h1>
          <p className="mt-0.5 text-xs text-slate-400">
            Store repeatable Guide or Act prompts for one-click launch.
          </p>
        </div>

        <button
          type="button"
          onClick={() => {
            setEditing(createEmptyWorkflowDraft('act'));
            setValidationError('');
          }}
          className="inline-flex items-center gap-1.5 rounded-lg bg-cyan-500/15 px-3 py-1.5 text-xs font-semibold text-cyan-300 transition duration-150 hover:bg-cyan-500/25"
        >
          <Plus className="h-3.5 w-3.5" />
          New Workflow
        </button>
      </header>

      {/* Create / Edit Workflow Form */}
      {editing && (
        <form
          onSubmit={(e) => void handleSubmit(e)}
          className="openbot-card space-y-3 p-4"
        >
          <div className="flex items-center justify-between">
            <h2 className="text-sm font-semibold text-slate-100">
              {editing.id ? 'Edit Workflow' : 'Create Workflow'}
            </h2>
            <div className="flex rounded-lg border border-[#1F242E] bg-[#0B0D10] p-0.5 text-xs">
              {(['guide', 'act'] as AgentMode[]).map((m) => (
                <button
                  key={m}
                  type="button"
                  onClick={() => setEditing({ ...editing, mode: m })}
                  className={`inline-flex items-center gap-1 rounded-md px-2.5 py-1 capitalize transition duration-150 ${
                    editing.mode === m
                      ? 'bg-cyan-500/20 text-cyan-200'
                      : 'text-slate-400 hover:text-slate-200'
                  }`}
                >
                  {m === 'guide' ? (
                    <Sparkles className="h-3 w-3" />
                  ) : (
                    <MousePointerClick className="h-3 w-3" />
                  )}
                  {m}
                </button>
              ))}
            </div>
          </div>

          <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
            <label className="flex flex-col gap-1 text-xs text-slate-400">
              <span>Name</span>
              <input
                type="text"
                value={editing.name}
                onChange={(e) =>
                  setEditing({ ...editing, name: e.target.value })
                }
                placeholder="Morning Inbox Triage"
                className="openbot-input px-3 py-1.5 text-xs"
              />
            </label>
            <label className="flex flex-col gap-1 text-xs text-slate-400">
              <span>Description</span>
              <input
                type="text"
                value={editing.description}
                onChange={(e) =>
                  setEditing({ ...editing, description: e.target.value })
                }
                placeholder="Open mail client and summarize unread messages"
                className="openbot-input px-3 py-1.5 text-xs"
              />
            </label>
          </div>

          <label className="flex flex-col gap-1 text-xs text-slate-400">
            <span>Agent Prompt</span>
            <textarea
              rows={3}
              value={editing.prompt}
              onChange={(e) =>
                setEditing({ ...editing, prompt: e.target.value })
              }
              placeholder="Open browser tab for mail and list urgent unread threads…"
              className="openbot-input resize-y px-3 py-2 font-mono text-xs"
            />
          </label>

          {validationError && (
            <p className="text-xs text-rose-400">{validationError}</p>
          )}

          <div className="flex justify-end gap-2">
            <button
              type="button"
              onClick={() => {
                setEditing(null);
                onClearDraft?.();
              }}
              className="rounded-lg border border-[#1F242E] bg-[#0B0D10] px-3 py-1.5 text-xs text-slate-300 hover:text-white"
            >
              Cancel
            </button>
            <button
              type="submit"
              disabled={busy}
              className="rounded-lg bg-cyan-400 px-3.5 py-1.5 text-xs font-semibold text-slate-950 transition duration-150 hover:bg-cyan-300 disabled:opacity-50"
            >
              Save Workflow
            </button>
          </div>
        </form>
      )}

      {/* Workflows List / Empty State */}
      {workflows.length === 0 ? (
        <section className="openbot-card flex flex-col items-center justify-center p-10 text-center">
          <div className="flex h-11 w-11 items-center justify-center rounded-xl border border-[#1F242E] bg-[#0B0D10] text-slate-400">
            <Layers className="h-5 w-5" />
          </div>
          <h2 className="mt-3 text-sm font-semibold text-slate-200">
            No saved workflows yet
          </h2>
          <p className="mt-1 max-w-sm text-xs text-slate-400">
            Create a reusable macro here or save any run directly from Action
            History.
          </p>
        </section>
      ) : (
        <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
          {workflows.map((wf) => (
            <article
              key={wf.id}
              data-workflow-card={wf.id}
              className="openbot-card flex flex-col justify-between p-4"
            >
              <div>
                <div className="flex items-start justify-between gap-2">
                  <h2 className="text-sm font-semibold text-slate-100">
                    {wf.name}
                  </h2>
                  <span
                    className={`shrink-0 rounded-md border px-2 py-0.5 font-mono text-[10px] uppercase ${
                      wf.mode === 'guide'
                        ? 'border-cyan-500/30 bg-cyan-500/10 text-cyan-300'
                        : 'border-violet-500/30 bg-violet-500/10 text-violet-300'
                    }`}
                  >
                    {wf.mode}
                  </span>
                </div>

                {wf.description && (
                  <p className="mt-1 text-xs text-slate-400">
                    {wf.description}
                  </p>
                )}

                <p className="mt-2.5 rounded-lg border border-[#1F242E] bg-[#0B0D10] p-2.5 font-mono text-[11px] text-slate-300">
                  {wf.prompt}
                </p>
              </div>

              <div className="mt-3 flex items-center justify-between gap-2 border-t border-[#1F242E] pt-3">
                <div className="flex items-center gap-1.5">
                  <button
                    type="button"
                    aria-label={`Edit ${wf.name}`}
                    onClick={() => setEditing(wf)}
                    className="rounded-lg border border-[#1F242E] bg-[#0B0D10] p-1.5 text-slate-400 transition duration-150 hover:border-slate-600 hover:text-slate-100"
                  >
                    <Edit3 className="h-3.5 w-3.5" />
                  </button>
                  <button
                    type="button"
                    aria-label={`Delete ${wf.name}`}
                    disabled={busy}
                    onClick={() => void onDeleteWorkflow(wf.id)}
                    className="rounded-lg border border-[#1F242E] bg-[#0B0D10] p-1.5 text-rose-400 transition duration-150 hover:border-rose-500/40 hover:bg-rose-500/10 disabled:opacity-40"
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                  </button>
                </div>

                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void onRunWorkflow(wf)}
                  className="inline-flex items-center gap-1.5 rounded-lg bg-cyan-500/15 px-3 py-1.5 text-xs font-semibold text-cyan-300 transition duration-150 hover:bg-cyan-500/25 disabled:opacity-50"
                >
                  <Play className="h-3.5 w-3.5 fill-current" />
                  Run ({wf.mode === 'guide' ? 'Guide' : 'Act'})
                </button>
              </div>
            </article>
          ))}
        </div>
      )}
    </div>
  );
}
