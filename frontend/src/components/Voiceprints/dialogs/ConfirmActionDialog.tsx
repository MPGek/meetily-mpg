export interface PendingConfirm {
  title: string;
  message: string;
  confirmLabel: string;
}

/** In-app confirmation for a destructive voiceprint action; hidden while `pending` is null. */
export function ConfirmActionDialog({
  pending,
  onClose,
  onConfirm,
}: {
  pending: PendingConfirm | null;
  onClose: () => void;
  onConfirm: () => void;
}) {
  if (!pending) return null;
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center">
      <div className="absolute inset-0 bg-black/40" onClick={onClose} aria-hidden />
      <div role="dialog" aria-modal="true" aria-label={pending.title} className="relative bg-white rounded-lg shadow-xl w-[420px] border p-4">
        <h4 className="font-semibold text-sm mb-2">{pending.title}</h4>
        <p className="text-sm text-gray-600 mb-3">{pending.message}</p>
        <div className="flex justify-end gap-2">
          <button className="text-xs px-3 py-1.5 bg-gray-100 rounded" onClick={onClose}>
            Cancel
          </button>
          <button className="text-xs px-3 py-1.5 bg-red-600 text-white rounded" onClick={onConfirm}>
            {pending.confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}
