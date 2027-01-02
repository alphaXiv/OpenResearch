import { useRef, useState } from "react";
import { Download, Lock, Puzzle, RefreshCw, ShieldCheck, Trash2, Upload } from "lucide-react";
import { Button, showAlert } from "./host";
import { ConfirmDeleteButton, NotesModal } from "./NotesUiPrimitives";
import {
  installExtensionFromCatalog,
  installExtensionFromFile,
  setExtensionEnabled,
  syncInstalledExtensions,
  uninstallExtension,
  useNoteExtensions,
} from "./extensionHost";
import { BUILTIN_NOTE_PLUGINS } from "./plugins/index";
import { useNoteComponents } from "./widgetStore";

const BUILTIN_SLASH_HINTS: Readonly<Record<string, readonly string[]>> = {
  chat: ["/chat"],
  paper: ["/paper", "/paper-list"],
};

export function ExtensionManagerModal({ onClose }: { onClose: () => void }) {
  const state = useNoteExtensions();
  const { cliCommand } = useNoteComponents();
  const fileInputRef = useRef<HTMLInputElement>(null);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [draggingFile, setDraggingFile] = useState(false);

  const runAction = async (key: string, fn: () => Promise<void>, okMessage: string) => {
    setBusyId(key);
    try {
      await fn();
      showAlert(okMessage, "success");
    } catch (error) {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    } finally {
      setBusyId(null);
    }
  };

  const handleFileList = (files: FileList | null) => {
    const file = files?.[0];
    if (!file) return;
    void runAction(
      "upload",
      async () => {
        const installed = await installExtensionFromFile(file);
        void installed;
      },
      `已安装扩展 ${file.name}`,
    );
  };

  const availableCatalog = state.catalog.filter((item) => !item.installed);
  const enabledCount = BUILTIN_NOTE_PLUGINS.length + state.installed.filter((e) => e.enabled).length;

  return (
    <NotesModal
      ariaLabel="插件中心"
      icon={<Puzzle size={15} />}
      title="插件中心"
      maxWidthClass="max-w-2xl"
      onClose={onClose}
      headerCenter={
        <span className="rounded-full border border-border-variant bg-surface/65 px-2 py-0.5 font-mono text-2xs text-subtext">
          已启用 {enabledCount}
        </span>
      }
      headerRight={
        <div className="flex items-center gap-1.5">
          <input
            ref={fileInputRef}
            type="file"
            accept=".orxplugin,.json,application/json"
            className="hidden"
            onChange={(e) => {
              handleFileList(e.target.files);
              e.target.value = "";
            }}
          />
          <Button
            size="small"
            variant="ghost"
            disabled={state.loading}
            onClick={() => void syncInstalledExtensions()}
          >
            <RefreshCw size={12} className={state.loading ? "animate-spin" : ""} />
            <span>刷新</span>
          </Button>
          <Button
            size="small"
            variant="primary"
            disabled={busyId === "upload"}
            onClick={() => fileInputRef.current?.click()}
          >
            <Upload size={12} />
            <span>安装 .orxplugin</span>
          </Button>
        </div>
      }
      footer={
        <div className="flex w-full flex-wrap items-center justify-between gap-2 text-2xs text-muted">
          <span className="truncate font-mono" title={state.pluginsDir}>
            扩展目录：{state.pluginsDir}
          </span>
          <span className="font-mono">CLI: {cliCommand} plugin ls | install | enable | disable | remove</span>
        </div>
      }
    >
      <div
        onDragOver={(e) => {
          e.preventDefault();
          if (!draggingFile) setDraggingFile(true);
        }}
        onDragLeave={(e) => {
          if (e.currentTarget === e.target) setDraggingFile(false);
        }}
        onDrop={(e) => {
          e.preventDefault();
          setDraggingFile(false);
          handleFileList(e.dataTransfer.files);
        }}
        className="flex flex-col gap-5"
      >
        {state.loadError && (
          <div role="alert" className="rounded-lg border border-accent-red/40 bg-accent-red/10 px-3 py-2 text-xs text-accent-red">
            扩展宿主同步失败：{state.loadError}
          </div>
        )}
        <section>
          <div className="mb-2 flex items-center justify-between">
            <h3 className="m-0 text-xs font-semibold tracking-wide text-subtext">
              已安装插件 ({BUILTIN_NOTE_PLUGINS.length + state.installed.length})
            </h3>
            <span className="text-2xs text-muted">热插拔生效 · 无需刷新页面</span>
          </div>

          <div className="flex flex-col gap-2">
            {BUILTIN_NOTE_PLUGINS.map((plugin) => {
              const commands = BUILTIN_SLASH_HINTS[plugin.id] ?? [];
              return (
                <div
                  key={plugin.id}
                  className="flex items-start justify-between gap-3 rounded-xl border border-border-variant bg-surface/35 px-3.5 py-2.5"
                >
                  <div className="flex min-w-0 items-start gap-2.5">
                    <span className="mt-0.5 flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-border-variant bg-background text-base">
                      {plugin.icon || "🧩"}
                    </span>
                    <div className="min-w-0">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="text-xs font-semibold text-text">{plugin.name}</span>
                        <span className="inline-flex items-center gap-1 rounded-full border border-accent-blue-border bg-accent-blue-subtle px-1.5 py-0.2 text-2xs font-medium text-accent-blue">
                          <ShieldCheck size={10} />
                          <span>核心内置</span>
                        </span>
                        <span className="font-mono text-2xs text-muted">v{plugin.version ?? "1.0.0"}</span>
                      </div>
                      {plugin.description && (
                        <p className="mt-0.5 mb-0 text-xs text-subtext">{plugin.description}</p>
                      )}
                      {commands.length > 0 && (
                        <div className="mt-1.5 flex flex-wrap items-center gap-1">
                          {commands.map((cmd) => (
                            <span
                              key={cmd}
                              className="rounded border border-border-variant bg-background px-1.5 py-0.2 font-mono text-2xs text-muted"
                            >
                              {cmd}
                            </span>
                          ))}
                        </div>
                      )}
                    </div>
                  </div>

                  <span
                    title="核心内置插件不可卸载"
                    className="mt-1 inline-flex shrink-0 items-center gap-1 rounded-md border border-border-variant bg-background px-2 py-1 text-2xs text-muted"
                  >
                    <Lock size={10.5} />
                    <span>已内置</span>
                  </span>
                </div>
              );
            })}

            {state.installed.map((ext) => {
              const { id, name, version, description, icon, slashCommands } = ext.manifest;
              const runtimeError = state.runtimeErrors[id];
              const isBusy = busyId === id;
              return (
                <div
                  key={id}
                  className={`flex items-start justify-between gap-3 rounded-xl border px-3.5 py-2.5 transition-colors ${
                    ext.enabled
                      ? "border-border bg-background"
                      : "border-border-variant/70 bg-surface/25 opacity-80"
                  }`}
                >
                  <div className="flex min-w-0 items-start gap-2.5">
                    <span className="mt-0.5 flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-border-variant bg-surface/60 text-base">
                      {icon || "🧩"}
                    </span>
                    <div className="min-w-0">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="text-xs font-semibold text-text">{name}</span>
                        <span className="rounded bg-surface px-1.5 py-0.2 font-mono text-2xs text-muted">
                          v{version}
                        </span>
                        <span className="font-mono text-2xs text-muted">{id}</span>
                      </div>
                      {description && (
                        <p className="mt-0.5 mb-0 text-xs text-subtext">{description}</p>
                      )}
                      {slashCommands && slashCommands.length > 0 && (
                        <div className="mt-1.5 flex flex-wrap items-center gap-1">
                          {slashCommands.map((cmd) => (
                            <span
                              key={cmd}
                              className="rounded border border-border-variant bg-surface/50 px-1.5 py-0.2 font-mono text-2xs text-muted"
                            >
                              {cmd}
                            </span>
                          ))}
                        </div>
                      )}
                      {runtimeError && (
                        <p role="alert" className="mt-1 mb-0 font-mono text-2xs text-accent-red">
                          加载失败：{runtimeError}
                        </p>
                      )}
                    </div>
                  </div>

                  <div className="mt-1 flex shrink-0 items-center gap-2">
                    <button
                      type="button"
                      role="switch"
                      aria-checked={ext.enabled}
                      aria-label={ext.enabled ? `停用 ${name}` : `启用 ${name}`}
                      disabled={isBusy}
                      onClick={() =>
                        void runAction(
                          id,
                          () => setExtensionEnabled(id, !ext.enabled),
                          ext.enabled ? `已停用 ${name}` : `已启用 ${name}`,
                        )
                      }
                      className={`relative inline-flex h-5 w-9 shrink-0 cursor-pointer items-center rounded-full border transition-colors disabled:opacity-50 ${
                        ext.enabled
                          ? "border-accent-blue bg-accent-blue"
                          : "border-border bg-surface"
                      }`}
                    >
                      <span
                        className={`inline-block h-3.5 w-3.5 rounded-full bg-background shadow-2xs transition-transform ${
                          ext.enabled ? "translate-x-4" : "translate-x-0.5"
                        }`}
                      />
                    </button>
                    <ConfirmDeleteButton
                      requireConfirm
                      icon={<Trash2 size={12} />}
                      confirmLabel="确认卸载"
                      ariaLabel={`卸载 ${name}`}
                      confirmAriaLabel={`确认卸载扩展 ${name}`}
                      title={`卸载 ${name}`}
                      onDelete={() =>
                        void runAction(id, () => uninstallExtension(id), `已卸载 ${name}`)
                      }
                      buttonClassName="flex h-6 w-6 cursor-pointer items-center justify-center rounded text-muted transition-colors hover:bg-accent-red-subtle hover:text-ink-red"
                    />
                  </div>
                </div>
              );
            })}
          </div>
        </section>

        <section>
          <div className="mb-2 flex items-center justify-between">
            <h3 className="m-0 text-xs font-semibold tracking-wide text-subtext">
              精选扩展一键安装 & 本地包导入
            </h3>
            <span className="text-2xs text-muted">支持 .orxplugin/v1 扩展包</span>
          </div>

          <div
            className={`mb-3 flex flex-col items-center justify-center gap-1.5 rounded-xl border border-dashed px-4 py-4 text-center transition-colors ${
              draggingFile
                ? "border-accent-blue bg-accent-blue-subtle/60 text-text"
                : "border-border bg-surface/30 text-subtext"
            }`}
          >
            <Upload size={16} className="text-muted" />
            <div className="text-xs font-medium text-text">
              拖放 <code className="font-mono">.orxplugin</code> 文件到此处安装，或点击右上角选择本地文件
            </div>
            <div className="text-2xs text-muted">
              与 Zotero / 浏览器扩展一致：安装后保存在用户目录，支持随时启用、停用与卸载
            </div>
          </div>

          {availableCatalog.length === 0 ? (
            <div className="rounded-xl border border-border-variant bg-surface/25 px-3.5 py-3 text-center text-xs text-muted">
              所有精选扩展均已安装。你仍可通过拖放或文件选择器安装任意自定义 <code className="font-mono">.orxplugin</code> 扩展包。
            </div>
          ) : (
            <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
              {availableCatalog.map((item) => {
                const { id, name, version, description, icon, slashCommands } = item.manifest;
                const isBusy = busyId === id;
                return (
                  <div
                    key={id}
                    className="flex flex-col justify-between gap-2.5 rounded-xl border border-border-variant bg-background p-3 transition-colors hover:border-border"
                  >
                    <div className="flex items-start gap-2.5">
                      <span className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-border-variant bg-surface/60 text-base">
                        {icon || "🧩"}
                      </span>
                      <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="text-xs font-semibold text-text">{name}</span>
                          <span className="font-mono text-2xs text-muted">v{version}</span>
                          {item.source === "disk" && (
                            <span className="rounded bg-surface px-1 py-0.2 font-mono text-2xs text-subtext">
                              .orxplugin
                            </span>
                          )}
                        </div>
                        {description && (
                          <p className="mt-0.5 mb-0 text-2xs leading-relaxed text-subtext">
                            {description}
                          </p>
                        )}
                      </div>
                    </div>

                    <div className="flex items-center justify-between gap-2">
                      <div className="flex flex-wrap items-center gap-1">
                        {(slashCommands ?? []).map((cmd) => (
                          <span
                            key={cmd}
                            className="rounded border border-border-variant bg-surface/50 px-1.5 py-0.2 font-mono text-2xs text-muted"
                          >
                            {cmd}
                          </span>
                        ))}
                      </div>
                      {item.source === "disk" ? (
                        <Button
                          size="small"
                          variant="primary"
                          disabled={isBusy}
                          onClick={() =>
                            void runAction(
                              id,
                              async () => {
                                await installExtensionFromCatalog(id, item.source);
                              },
                              `已安装并启用 ${name}`,
                            )
                          }
                        >
                          <Download size={11.5} />
                          <span>{isBusy ? "安装中…" : "安装"}</span>
                        </Button>
                      ) : (
                        <Button
                          size="small"
                          variant="ghost"
                          disabled={busyId === "upload"}
                          aria-label={`选择本地 ${id}.orxplugin 文件安装`}
                          onClick={() => fileInputRef.current?.click()}
                        >
                          <Upload size={11.5} />
                          <span>导入包</span>
                        </Button>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </section>
      </div>
    </NotesModal>
  );
}
