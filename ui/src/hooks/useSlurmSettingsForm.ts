import { useQuery } from "@tanstack/react-query";
import { useEffect, useEffectEvent, useRef, useState } from "react";
import { FieldErrors, type SlurmSettings } from "@/api/api";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutSaveSlurmSettings } from "@/mutations/settings";
import { errorText } from "@/utils/errorText";

const SLURM_FIELDS_WITH_ERRORS = ["qos", "timeLimit", "mem", "sbatchArgs"];

const EMPTY_FORM = { host: "", partition: "", account: "", qos: "", timeLimit: "", cpusPerTask: "", mem: "", sbatchArgs: "", requestOneTask: true };

export function useSlurmSettingsForm() {
  const workspace = useWorkspace();
  const settingsQuery = useQuery(workspace.queries.getSlurmSettingsQuery());
  const settings = settingsQuery.data ?? null;
  const loadError = settings ? null : settingsQuery.error?.message ?? null;
  const [form, setForm] = useState(EMPTY_FORM);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [fieldErrors, setFieldErrors] = useState<Partial<Record<string, string[]>>>({});

  const showSaved = (s: SlurmSettings) => setForm({
    host: s.host ?? "",
    partition: s.partition ?? "",
    account: s.account ?? "",
    qos: s.qos ?? "",
    timeLimit: s.timeLimit ?? "",
    cpusPerTask: s.cpusPerTask === null ? "" : String(s.cpusPerTask),
    mem: s.mem ?? "",
    sbatchArgs: s.sbatchArgs.join("\n"),
    requestOneTask: s.requestOneTask,
  });
  const edit = (changes: Partial<typeof EMPTY_FORM>) => setForm((current) => ({ ...current, ...changes }));
  const clearFieldError = (field: string) => setFieldErrors(({ [field]: _, ...rest }) => rest);
  const sbatchArgList = form.sbatchArgs.split("\n").map((line) => line.trim()).filter(Boolean);
  const matchesSaved = (s: SlurmSettings) =>
    form.host === (s.host ?? "")
    && form.partition.trim() === (s.partition ?? "")
    && form.account.trim() === (s.account ?? "")
    && form.qos.trim() === (s.qos ?? "")
    && form.timeLimit.trim() === (s.timeLimit ?? "")
    && form.cpusPerTask.trim() === (s.cpusPerTask === null ? "" : String(s.cpusPerTask))
    && form.mem.trim() === (s.mem ?? "")
    && sbatchArgList.join("\n") === s.sbatchArgs.join("\n")
    && form.requestOneTask === s.requestOneTask;
  const launchOptions = settings?.sbatchArgs !== undefined;

  const previousSettings = useRef<SlurmSettings | null>(null);
  const editsMatch = useEffectEvent(matchesSaved);
  useEffect(() => {
    const previous = previousSettings.current;
    previousSettings.current = settings;
    if (settings && (!previous || editsMatch(previous))) showSaved(settings);
  }, [settings]);

  const unchanged = settings !== null && matchesSaved(settings);

  async function save() {
    if (saving) return;
    setSaving(true);
    setError(null);
    setFieldErrors({});
    try {
      showSaved(await mutSaveSlurmSettings.runAsHeadlessPromise(workspace, {
        host: form.host,
        partition: form.partition.trim(),
        account: form.account.trim(),
        timeLimit: form.timeLimit.trim(),
        cpusPerTask: Number(form.cpusPerTask.trim()) || 0,
        mem: form.mem.trim(),
        ...(launchOptions && { qos: form.qos.trim(), sbatchArgs: sbatchArgList, requestOneTask: form.requestOneTask }),
      }, {}));
    } catch (err) {
      if (err instanceof FieldErrors) {
        setFieldErrors(err.fields);
        if (Object.keys(err.fields).some((field) => !SLURM_FIELDS_WITH_ERRORS.includes(field))) setError(err.message);
        return;
      }
      setError(errorText(err));
    } finally {
      setSaving(false);
    }
  }

  return { settings, loadError, form, edit, fieldErrors, clearFieldError, launchOptions, unchanged, saving, error, save };
}
