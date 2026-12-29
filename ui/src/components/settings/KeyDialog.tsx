import { useRef, useState } from "react";
import type { AgentIcon } from "@/api/api";
import type { DialogContentProps } from "@/components/ui/dialogs";
import { m } from "@/paraglide/messages.js";
import { KeyField } from "./AgentSignInPanels";
import { TileMark } from "./AgentTiles";
import type { AgentTile, KeySignIn } from "@/utils/agentProviders";
import { AgentIconTile, BRAND_ICON } from "./AgentIcon";
import { Button, DialogContent, DialogTitle, Spinner } from "@/components/ui";

export function KeyDialog({ name, icon, tile, method, adding, save, confirm, cancel, isDisabled, isPending, errorMessage }: DialogContentProps<() => Promise<void>> & {
  name: string;
  icon?: AgentIcon;
  tile: AgentTile;
  method?: KeySignIn;
  adding?: boolean;
  save: (key: string) => Promise<void>;
}) {
  const [key, setKey] = useState("");
  const inputRef = useRef<HTMLInputElement>(null);
  const ready = key.trim().length > 0 && !isDisabled;

  return (
    <DialogContent
      initialFocus={inputRef}
      className="w-140 p-5 text-text"
      render={<form onSubmit={(event) => {
        event.preventDefault();
        if (ready) confirm(() => save(key.trim()));
      }} />}
    >
      <div className="flex items-center gap-3">
        <AgentIconTile icon={icon ?? BRAND_ICON} brand={(size) => <TileMark tile={tile} size={size} />} />
        <DialogTitle className="m-0 text-xl font-medium">{(adding ? m.provider_key_add_title : m.provider_key_replace_title)({ name })}</DialogTitle>
      </div>
      <div className="mt-4">
        <KeyField method={method} name={tile.name} value={key} disabled={isDisabled} onChange={setKey} inputRef={inputRef} />
      </div>
      {errorMessage && <p role="alert" className="mt-3 text-sm text-accent-red">{errorMessage}</p>}
      <div className="mt-5 flex justify-end gap-2">
        <Button type="button" onClick={cancel} disabled={isPending}>{m.settings_page_cancel()}</Button>
        <Button type="submit" variant="primary" disabled={!ready}>
          {isPending && <Spinner />}{adding ? m.common_save() : m.provider_key_replace()}
        </Button>
      </div>
    </DialogContent>
  );
}
