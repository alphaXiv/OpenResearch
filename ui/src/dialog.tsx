import {
  useLayoutEffect,
  useRef,
  useState,
  type FC,
  type HTMLInputTypeAttribute,
  type ReactNode,
} from "react";
import {
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Input,
  Spinner,
  Textarea,
} from "./components/ui";
import { m } from "./paraglide/messages.js";

type Awaitable<T> = T | PromiseLike<T>;

export interface DialogOptions<FormResult> {
  onConfirm: (result: FormResult) => Awaitable<void>;
  onCancel: (() => Awaitable<void>) | "disable" | "close";
}

export interface ConfirmDialogOptions {
  title: ReactNode;
  description: ReactNode;
  destructive?: boolean;
  confirmLabel?: string;
  cancelLabel?: string;
}

export interface TextDialogOptions {
  title: ReactNode;
  description: ReactNode;
  placeholder?: string;
  initialValue?: string;
  destructive?: boolean;
  confirmLabel?: string;
  type?: HTMLInputTypeAttribute | "multiline";
  validateInput?: (str: string) => boolean;
}

type CallerProps<Props> = Omit<Props, keyof DialogContentProps<unknown>>;

export interface CustomDialogOptions<Result, Props> {
  component: FC<Props> & FC<DialogContentProps<Result> & CallerProps<Props>>;
  props: CallerProps<Props>;
}

export interface DialogContentProps<Result> {
  confirm: (result: Result) => void;
  cancel: () => void;
  cancelable: boolean;
  isDisabled: boolean;
  isPending: boolean;
  errorMessage: string | null;
}

function ConfirmDialogContent({
  title,
  description,
  destructive,
  confirmLabel,
  cancelLabel,
  cancel,
  confirm,
  cancelable,
  isDisabled,
  isPending,
  errorMessage,
}: DialogContentProps<void> & {
  title: ReactNode;
  description: ReactNode;
  destructive: boolean;
  confirmLabel: string;
  cancelLabel: string;
}) {
  const confirmRef = useRef<HTMLButtonElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);

  return (
    <DialogContent initialFocus={destructive && cancelable ? cancelRef : confirmRef}>
      <DialogHeader>
        <DialogTitle>{title}</DialogTitle>
        <DialogDescription>{description}</DialogDescription>
      </DialogHeader>
      {errorMessage != null && <DialogError>{errorMessage}</DialogError>}
      <DialogFooter>
        {cancelable && (
          <Button ref={cancelRef} onClick={cancel} disabled={isDisabled}>
            {cancelLabel}
          </Button>
        )}
        <Button
          ref={confirmRef}
          variant={destructive ? "danger" : "primary"}
          disabled={isDisabled}
          onClick={() => confirm()}
        >
          {isPending && <Spinner />}
          {confirmLabel}
        </Button>
      </DialogFooter>
    </DialogContent>
  );
}

function TextDialogContent({
  title,
  description,
  destructive = false,
  initialValue = "",
  placeholder,
  confirmLabel,
  cancel,
  confirm,
  cancelable,
  isDisabled,
  isPending,
  errorMessage,
  validateInput,
  type = "text",
}: DialogContentProps<string> &
  TextDialogOptions & {
    confirmLabel: string;
    validateInput: (str: string) => boolean;
  }) {
  const [value, setValue] = useState(initialValue);
  const canSubmit = validateInput(value);

  return (
    <DialogContent
      render={
        <form
          action="#"
          onSubmit={(event) => {
            event.preventDefault();
            if (canSubmit) confirm(value);
          }}
        />
      }
    >
      <DialogHeader>
        <DialogTitle>{title}</DialogTitle>
        <DialogDescription>{description}</DialogDescription>
      </DialogHeader>
      {errorMessage != null && <DialogError>{errorMessage}</DialogError>}
      {type === "multiline" ? (
        <Textarea
          className="my-4 min-h-24"
          value={value}
          placeholder={placeholder}
          disabled={isDisabled}
          onChange={(event) => setValue(event.target.value)}
          onKeyDown={(event) => {
            if ((event.ctrlKey || event.metaKey) && event.key === "Enter") {
              event.preventDefault();
              event.currentTarget.form?.requestSubmit();
            }
          }}
        />
      ) : (
        <Input
          className="my-4"
          type={type}
          value={value}
          placeholder={placeholder}
          disabled={isDisabled}
          onChange={(event) => setValue(event.target.value)}
        />
      )}
      <DialogFooter>
        {cancelable && (
          <Button type="button" onClick={cancel} disabled={isDisabled}>
            {m.common_cancel()}
          </Button>
        )}
        <Button
          type="submit"
          variant={destructive ? "danger" : "primary"}
          disabled={!canSubmit || isDisabled}
        >
          {isPending && <Spinner />}
          {confirmLabel}
        </Button>
      </DialogFooter>
    </DialogContent>
  );
}

function FormDialogContent({ title, render, cancel }: DialogContentProps<void> & { title: ReactNode; render: (close: () => void) => ReactNode }) {
  return (
    <DialogContent className="max-h-[85vh] w-lg overflow-y-auto">
      <DialogHeader>
        <DialogTitle>{title}</DialogTitle>
      </DialogHeader>
      {render(cancel)}
    </DialogContent>
  );
}

function DialogError({ children }: { children: ReactNode }) {
  return (
    <p role="alert" className="mt-3 mb-0 text-sm text-accent-red">
      {children}
    </p>
  );
}

interface DialogControls extends Omit<DialogContentProps<unknown>, "confirm"> {
  submit: (onConfirm: () => Awaitable<void>) => void;
}

interface DialogItem {
  id: string;
  open: boolean;
  isDisabled: boolean;
  isPending: boolean;
  error?: unknown;
  isError: boolean;
  render: (controls: DialogControls) => ReactNode;
  onCancel: (() => Awaitable<void>) | null;
}

export function createDialogs() {
  function showConfirmDialog(opts: ConfirmDialogOptions & DialogOptions<void>) {
    showCustomDialog({
      component: ConfirmDialogContent,
      onCancel: opts.onCancel,
      onConfirm: opts.onConfirm,
      props: {
        confirmLabel: opts.confirmLabel ?? (opts.onCancel === "disable" ? m.common_ok() : m.common_confirm()),
        cancelLabel: opts.cancelLabel ?? m.common_cancel(),
        description: opts.description,
        destructive: opts.destructive ?? false,
        title: opts.title,
      },
    });
  }

  function showTextDialog(opts: TextDialogOptions & DialogOptions<string>) {
    showCustomDialog({
      component: TextDialogContent,
      onCancel: opts.onCancel,
      onConfirm: opts.onConfirm,
      props: {
        confirmLabel: opts.confirmLabel ?? m.common_submit(),
        description: opts.description,
        destructive: opts.destructive ?? false,
        title: opts.title,
        placeholder: opts.placeholder,
        initialValue: opts.initialValue,
        type: opts.type ?? "text",
        validateInput: opts.validateInput ?? ((value) => value.length > 0),
      },
    });
  }

  function showCustomDialog<FormResult, Props>(opts: CustomDialogOptions<FormResult, Props> & DialogOptions<FormResult>) {
    const { props, onConfirm } = opts;
    const Component: FC<DialogContentProps<FormResult> & CallerProps<Props>> = opts.component;
    requestAnimationFrame(() => {
      const push = pushDialog ?? ((item: DialogItem) => { waiting.push(item); });
      push({
        id: crypto.randomUUID(),
        onCancel: opts.onCancel === "disable" ? null : opts.onCancel === "close" ? () => {} : opts.onCancel,
        render: ({ submit, ...controls }) => (
          <Component {...props} {...controls} confirm={(result) => submit(() => onConfirm(result))} />
        ),
        open: true,
        isDisabled: false,
        isPending: false,
        isError: false,
      });
    });
  }

  function showFormDialog(title: ReactNode, render: (close: () => void) => ReactNode) {
    showCustomDialog({
      component: FormDialogContent,
      props: { title, render },
      onConfirm: () => {},
      onCancel: "close",
    });
  }

  let pushDialog: ((item: DialogItem) => void) | null = null;
  const waiting: DialogItem[] = [];

  function DialogManager() {
    const [dialogs, setDialogs] = useState<DialogItem[]>([]);
    const dialogsRef = useRef(dialogs);
    dialogsRef.current = dialogs;

    useLayoutEffect(() => {
      pushDialog = (item) => setDialogs((prev) => prev.concat(item));
      setDialogs((prev) => [...prev.filter((dialog) => dialog.open), ...waiting.splice(0)]);
    }, []);

    const getDialog = (id: string) => dialogsRef.current.find((dialog) => dialog.id === id);

    const updateDialog = (id: string, patch: Partial<DialogItem>) =>
      setDialogs((prev) =>
        prev.map((dialog) =>
          dialog.id === id ? { ...dialog, ...patch } : dialog,
        ),
      );

    const closeDialog = (id: string) => updateDialog(id, { open: false, isDisabled: true, isPending: false });

    const cancelDialog = (id: string) => {
      const dialog = getDialog(id);
      if (!dialog?.open || dialog.isDisabled) return;
      updateDialog(id, { isDisabled: true });
      new Promise<void>((resolve) => resolve(dialog.onCancel?.()))
        .then(() => closeDialog(id))
        .catch(() => updateDialog(id, { isDisabled: false }));
    };

    const confirmDialog = (id: string, onConfirm: () => Awaitable<void>) => {
      const dialog = getDialog(id);
      if (!dialog?.open || dialog.isDisabled) return;
      updateDialog(id, { isDisabled: true, isPending: true, isError: false });
      new Promise<void>((resolve) => resolve(onConfirm()))
        .then(() => closeDialog(id))
        .catch((error) => {
          updateDialog(id, { isDisabled: false, isPending: false, isError: false });
          requestAnimationFrame(() => updateDialog(id, { isError: true, error }));
        });
    };

    return dialogs.map(
      ({
        id,
        open,
        isDisabled,
        isPending,
        render,
        onCancel,
        isError,
        error,
      }) => (
        <Dialog
          key={id}
          open={open}
          onOpenChange={
            onCancel && !isDisabled
              ? (nextOpen) => {
                  if (!nextOpen) cancelDialog(id);
                }
              : undefined
          }
          onOpenChangeComplete={(nextOpen) => {
            if (!nextOpen) setDialogs((prev) => prev.filter((dialog) => dialog.id !== id));
          }}
          error={isError}
        >
          {render({
            submit: (onConfirm) => confirmDialog(id, onConfirm),
            cancel: () => cancelDialog(id),
            isDisabled,
            isPending,
            errorMessage: isError
              ? error instanceof Error
                ? error.message
                : String(error)
              : null,
            cancelable: onCancel != null && !isDisabled,
          })}
        </Dialog>
      ),
    );
  }
  return {
    showConfirmDialog,
    showTextDialog,
    showCustomDialog,
    showFormDialog,
    DialogManager,
  };
}
