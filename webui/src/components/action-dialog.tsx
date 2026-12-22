import * as Dialog from '@radix-ui/react-dialog';
import { useT } from '@/lib/i18n';

export function ActionDialog({ title, message, close, confirm, label }: {
  title: string;
  message: string;
  close: () => void;
  confirm?: () => void;
  label?: string;
}) {
  const t = useT();
  return <Dialog.Root open onOpenChange={open => { if (!open) close(); }}>
    <Dialog.Portal>
      <Dialog.Overlay className="fixed inset-0 z-50 bg-black/50" />
      <Dialog.Content className="fixed left-1/2 top-1/2 z-50 w-[calc(100%-2rem)] max-w-sm -translate-x-1/2 -translate-y-1/2 rounded-xl border border-border bg-card p-6 text-foreground shadow-xl">
        <Dialog.Title className="text-base font-semibold">{title}</Dialog.Title>
        <Dialog.Description className="mb-5 mt-2 max-h-[60vh] overflow-auto whitespace-pre-wrap break-words text-sm text-muted-foreground">{message}</Dialog.Description>
        <div className="flex justify-end gap-2">
          <Dialog.Close className="rounded-lg border border-border px-4 py-1.5 text-sm hover:bg-accent">{t(confirm ? 'common.cancel' : 'common.ok')}</Dialog.Close>
          {confirm && <button className="rounded-lg bg-destructive px-4 py-1.5 text-sm text-destructive-foreground hover:opacity-90"
            onClick={() => { close(); confirm(); }}>{label ?? t('common.confirm')}</button>}
        </div>
      </Dialog.Content>
    </Dialog.Portal>
  </Dialog.Root>;
}
