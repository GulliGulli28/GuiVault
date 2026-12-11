/** Le pont de la biométrie (`src/lib/platform.ts`) : vers le plugin Kotlin de
 * l'application Android (`app-tauri/src/biometric.rs`, `BiometricPlugin.kt`),
 * ou vers Windows Hello (`app-tauri/src/hello.rs`). Ailleurs, ni l'un ni
 * l'autre : pas de pont. */
import { invoke } from "@tauri-apps/api/core";
import { setBiometricBridge, type BiometricBridge } from "../../src/lib/platform";
import { t } from "../../src/lib/i18n";
import { isMobile } from "./mobile";

type Status = "ready" | "not-enrolled" | "unavailable";

export async function installBiometric(): Promise<void> {
  if (!isMobile()) return installHello();
  const status = await invoke<{ value: string }>("plugin:biometric|status").then((r) => r.value, () => null);
  if (!status) return;
  const bridge: BiometricBridge = {
    system: "android",
    status: () => invoke<{ value: Status }>("plugin:biometric|status").then((r) => r.value),
    state: (id) => invoke("plugin:biometric|state", { id }),
    enable: (id, secret) => invoke("plugin:biometric|enable", { id, secret, title: t("Déverrouillage biométrique") }),
    unlock: (id, subtitle) => invoke("plugin:biometric|unlock", { id, title: t("Déverrouiller GuiVault"), subtitle }),
    touch: (id) => invoke<void>("plugin:biometric|touch", { id }),
    disable: (id) => invoke<void>("plugin:biometric|disable", { id }),
  };
  setBiometricBridge(bridge);
}

async function installHello(): Promise<void> {
  const status = () => invoke<Status | null>("hello_status");
  if (!(await status().catch(() => null))) return;
  const bridge: BiometricBridge = {
    system: "windows",
    status: async () => (await status()) ?? "unavailable",
    state: (id) => invoke("hello_state", { id }),
    enable: (id, secret) => invoke("hello_enable", { id, secret }),
    unlock: (id) => invoke("hello_unlock", { id }),
    // Le secret ne passe que si ce coffre s'en sert.
    touch: async (id, secret) => {
      const { enabled } = await bridge.state(id);
      const value = enabled ? secret() : null;
      if (value) await invoke("hello_touch", { id, secret: value });
    },
    disable: async (id) => {
      const r = await invoke<{ ok: boolean; message?: string }>("hello_disable", { id });
      if (!r.ok) throw new Error(r.message);
    },
  };
  setBiometricBridge(bridge);
}
