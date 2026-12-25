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
  return (
    <section
      role="alertdialog"
      aria-labelledby="approval-title"
      aria-describedby="approval-reason"
      className="animate-skydive-pop mt-2 w-full max-w-[640px] rounded-3xl border border-amber-300/40 bg-slate-950/90 p-3.5 text-slate-100 shadow-[0_18px_48px_rgba(0,0,0,0.6),0_0_32px_rgba(245,158,11,0.18)] backdrop-blur-xl"
    >
      <div className="flex items-start justify-between gap-3">
        <div className="min-w-0">
          <h2
            id="approval-title"
            className="text-xs font-bold uppercase tracking-wider text-amber-300"
          >
            Approval required · {request.risk_level}
          </h2>
          <p className="mt-1 text-sm font-semibold">{request.action_summary}</p>
          <p id="approval-reason" className="mt-1 text-xs text-slate-300">
            {request.reason}
          </p>
        </div>
        <div className="flex shrink-0 gap-2">
          <button
            type="button"
            disabled={resolving}
            onClick={() => onResolve(false)}
            className="rounded-full border border-white/15 bg-white/[0.04] px-3 py-1.5 text-xs font-semibold text-slate-200 transition hover:bg-white/10 disabled:opacity-50"
          >
            Deny
          </button>
          <button
            type="button"
            disabled={resolving}
            onClick={() => onResolve(true)}
            className="rounded-full bg-gradient-to-br from-amber-300 to-amber-500 px-3.5 py-1.5 text-xs font-bold text-slate-950 shadow-[0_0_18px_rgba(245,158,11,0.45)] ring-1 ring-white/30 transition hover:scale-105 disabled:opacity-50 disabled:hover:scale-100"
          >
            Approve
          </button>
        </div>
      </div>
    </section>
  );
}
