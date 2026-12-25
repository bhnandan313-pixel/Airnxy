import { ShieldAlert } from 'lucide-react';
import type { ApprovalRequest } from '../../types/skydive';

export function ApprovalBanner({
  request,
  resolving,
  onResolve,
}: {
  request: ApprovalRequest;
  resolving: boolean;
  onResolve: (approved: boolean) => void;
}) {
  const isCritical =
    request.risk_level === 'critical' || request.risk_level === 'high';

  return (
    <section
      role="alertdialog"
      aria-labelledby="approval-title"
      aria-describedby="approval-reason"
      className={`animate-skydive-pop w-full max-w-[644px] rounded-2xl border px-3.5 py-2.5 text-slate-100 shadow-[0_14px_40px_rgba(0,0,0,0.68)] backdrop-blur-xl ${
        isCritical
          ? 'border-rose-400/50 bg-slate-950/95 shadow-[0_0_26px_rgba(244,63,94,0.22)]'
          : 'border-amber-300/45 bg-slate-950/95 shadow-[0_0_26px_rgba(245,158,11,0.18)]'
      }`}
    >
      <div className="flex items-center justify-between gap-3">
        <div className="flex min-w-0 items-start gap-2.5">
          <span
            className={`mt-0.5 flex h-6 w-6 shrink-0 items-center justify-center rounded-full ${
              isCritical
                ? 'bg-rose-500/20 text-rose-300'
                : 'bg-amber-400/20 text-amber-300'
            }`}
          >
            <ShieldAlert className="h-3.5 w-3.5" />
          </span>
          <div className="min-w-0">
            <div className="flex items-center gap-1.5">
              <h2
                id="approval-title"
                className={`text-[10px] font-bold uppercase tracking-wider ${
                  isCritical ? 'text-rose-300' : 'text-amber-300'
                }`}
              >
                High-Stakes Confirmation
              </h2>
              <span
                className={`rounded-full px-1.5 py-0.5 text-[9px] font-bold uppercase ${
                  isCritical
                    ? 'bg-rose-500/25 text-rose-200'
                    : 'bg-amber-500/20 text-amber-200'
                }`}
              >
                {request.risk_level}
              </span>
            </div>
            <p className="mt-0.5 truncate text-xs font-semibold text-white">
              {request.action_summary}
            </p>
            <p
              id="approval-reason"
              className="mt-0.5 truncate text-[11px] text-slate-300"
            >
              {request.reason}
            </p>
          </div>
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          <button
            type="button"
            disabled={resolving}
            onClick={() => onResolve(false)}
            className="rounded-full border border-white/15 bg-white/[0.05] px-3 py-1 text-[11px] font-semibold text-slate-200 transition hover:bg-white/10 disabled:opacity-50"
          >
            Deny
          </button>
          <button
            type="button"
            disabled={resolving}
            onClick={() => onResolve(true)}
            className="rounded-full bg-gradient-to-br from-amber-300 to-amber-500 px-3.5 py-1 text-[11px] font-bold text-slate-950 shadow-[0_0_16px_rgba(245,158,11,0.45)] transition hover:brightness-105 disabled:opacity-50"
          >
            {resolving ? 'Applying…' : 'Approve'}
          </button>
        </div>
      </div>
    </section>
  );
}
