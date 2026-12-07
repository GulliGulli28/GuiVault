/** Le pont des fichiers clés (`src/lib/platform.ts` › `KeyFileBridge`) :
 * la boîte « Enregistrer sous » du système, puis `key_file_save`
 * (`app-tauri/src/lib.rs`). Au bureau seulement. */
import { invoke } from "@tauri-apps/api/core";
import { toApiError } from "../../src/lib/localHost";
import { setKeyFileBridge } from "../../src/lib/platform";
import { pickKeyFileDest } from "./dialogs";
import { isMobile } from "./mobile";

export function installKeyFiles() {
  if (isMobile()) return;
  setKeyFileBridge({
    async save(defaultName, bytes) {
      const path = await pickKeyFileDest(defaultName);
      if (!path) return null;
      await invoke<void>("key_file_save", { path, data: Array.from(bytes) }).catch((e) => { throw toApiError(e); });
      return path.split(/[\\/]/).pop() ?? path;
    },
  });
}
