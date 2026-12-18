import type { ApprovalRequest } from '../types/skydive';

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
      className="mt-2 w-full max-w-[630px] rounded-xl border border-amber-400/70 bg-slate-950/95 p-3 text-slate-100 shadow-xl"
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
            className="rounded-md border border-slate-600 px-2.5 py-1 text-xs text-slate-200 hover:bg-slate-800 disabled:opacity-50"
          >
            Deny
          </button>
          <button
            type="button"
            disabled={resolving}
            onClick={() => onResolve(true)}
            className="rounded-md bg-amber-400 px-2.5 py-1 text-xs font-bold text-slate-950 hover:bg-amber-300 disabled:opacity-50"
          >
            Approve
          </button>
        </div>
      </div>
    </section>
  );
}