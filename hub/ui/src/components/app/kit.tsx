import { useState } from "react";
import { refresh } from "@/lib/data";
import { toast } from "sonner";
import { Check, Copy } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription, AlertDialogFooter,
  AlertDialogHeader, AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";

type R = { ok: true } | { ok: false; error: string };

/** Run an API call (lib/api call()), toast the outcome, refresh the page's data. */
export function useAction() {
  const [pending, setPending] = useState(false);
  function run<T extends R>(f: () => Promise<T>, done?: string, after?: (r: Extract<T, { ok: true }>) => void) {
    setPending(true);
    f()
      .then((r) => {
        if (!r.ok) toast.error((r as { error: string }).error);
        else {
          if (done) toast.success(done);
          after?.(r as Extract<T, { ok: true }>);
          refresh();
        }
      })
      .catch((e: Error) => toast.error(e.message))
      .finally(() => setPending(false));
  }
  return { pending, run };
}

export function ConfirmButton({
  title, description, confirm, onConfirm, children, variant = "ghost", size = "sm", disabled,
}: {
  title: string;
  description: React.ReactNode;
  confirm: string;
  onConfirm: () => void;
  children: React.ReactNode;
  variant?: React.ComponentProps<typeof Button>["variant"];
  size?: React.ComponentProps<typeof Button>["size"];
  disabled?: boolean;
}) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button variant={variant} size={size} onClick={() => setOpen(true)} disabled={disabled}>
        {children}
      </Button>
      <AlertDialog open={open} onOpenChange={setOpen}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{title}</AlertDialogTitle>
            <AlertDialogDescription>{description}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>Cancel</AlertDialogCancel>
            <AlertDialogAction
              variant="destructive"
              onClick={() => {
                setOpen(false);
                onConfirm();
              }}
            >
              {confirm}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}

export function CopyButton({ text, label = "Copy" }: { text: string; label?: string }) {
  const [done, setDone] = useState(false);
  return (
    <Button
      variant="outline"
      size="sm"
      onClick={async () => {
        await navigator.clipboard.writeText(text);
        setDone(true);
        setTimeout(() => setDone(false), 1500);
      }}
    >
      {done ? <Check /> : <Copy />} {done ? "Copied" : label}
    </Button>
  );
}

/** Shows a secret exactly once (a generated password or key). */
export function SecretOnce({ secret, title, description, onClose }: { secret: string | null; title: string; description: string; onClose: () => void }) {
  return (
    <Dialog open={!!secret} onOpenChange={(o) => !o && onClose()}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>{description}</DialogDescription>
        </DialogHeader>
        <code className="block break-all rounded-md bg-code px-3 py-2.5 font-mono text-sm text-code-foreground">{secret}</code>
        <DialogFooter>
          {secret && <CopyButton text={secret} />}
          <Button onClick={onClose}>Done</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

export function Empty({ title, children, action }: { title: string; children?: React.ReactNode; action?: React.ReactNode }) {
  return (
    <div className="rounded-lg border border-dashed px-6 py-12 text-center">
      <p className="font-medium">{title}</p>
      {children && <p className="mx-auto mt-1 max-w-md text-sm text-muted-foreground">{children}</p>}
      {action && <div className="mt-4">{action}</div>}
    </div>
  );
}

export const selectClass =
  "h-8 w-full rounded-lg border border-input bg-transparent px-2.5 text-sm outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30";

/** Loading and error states for useData pages. */
export function Loading({ error }: { error?: string | null }) {
  if (error) return <div className="p-6 text-sm text-destructive">{error}</div>;
  return <div className="p-6 text-sm text-muted-foreground">Loading…</div>;
}
