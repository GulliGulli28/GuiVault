/** Le déverrouillage biométrique de l'application (`platform.ts`,
 * `BiometricBridge`) : Android (`docs/ANDROID.md`) et Windows Hello
 * (`docs/APP.md`). Le même code pour les deux ; seuls les mots changent
 * (`bioText`).
 *
 * Ce qui est confié au système : la user key et le compte enveloppé
 * (`AccountBlobs`, déjà chiffré) — de quoi rouvrir sans mot de passe. Un
 * coffre local se rouvre ainsi même après avoir quitté l'application ; un
 * compte du serveur, tant que sa session (les jetons) est vivante. Le mot de
 * passe maître reste demandé après un redémarrage de l'appareil et au bout
 * de 14 jours sans lui (`BiometricPlugin.kt`, `hello.rs`). */
import { useCallback, useEffect, useRef, useState } from "react";
import { baseUrl } from "./api";
import { fromBase64, toBase64, utf8 } from "./bytes";
import type { LocalHost } from "./localHost";
import { biometricBridge } from "./platform";
import { openLocalWithUserKey, resumeWithUserKey, type AccountBlobs, type LockedTarget, type SessionState } from "./session";
import { t, translated } from "./i18n";

export { biometricBridge };

/** La clé d'un coffre local, ou d'un compte sur un serveur. */
export function localBiometricId(path: string): string {
  return `local:${path}`;
}

export function serverBiometricId(userId: string): string {
  return `server:${baseUrl()}:${userId}`;
}

export function biometricId(state: SessionState): string | null {
  if (state.offline) return null;
  return state.local ? localBiometricId(state.local.path) : serverBiometricId(state.user.id);
}

export function targetBiometricId(t: LockedTarget): string {
  return t.kind === "local" ? localBiometricId(t.path) : serverBiometricId(t.userId);
}

interface Sealed {
  v: 1;
  user_key: string;
  blobs: AccountBlobs;
}

/** De quoi rouvrir cette session sans mot de passe (base64), à confier au
 * système et à personne d'autre. */
function sealable(state: SessionState): string | null {
  if (!state.blobs) return null;
  const sealed: Sealed = { v: 1, user_key: toBase64(state.account.userKey), blobs: state.blobs };
  const bytes = utf8.encode(JSON.stringify(sealed));
  const out = toBase64(bytes);
  bytes.fill(0);
  return out;
}

/** Après un déverrouillage par mot de passe : le délai avant de le
 * redemander repart. */
export function touchBiometric(state: SessionState): void {
  const b = biometricBridge();
  const id = biometricId(state);
  if (b && id) void b.touch(id, () => sealable(state)).catch(() => {});
}

const ANDROID = translated({
  unlock: "Déverrouiller par biométrie",
  hint: "Empreinte ou visage, au lieu de taper le mot de passe.",
  local: "Le mot de passe reste demandé après un redémarrage, et tous les 14 jours",
  server: "Tant que la session reste ouverte ; le mot de passe après un redémarrage",
  on: "Biométrie activée.",
  off: "Biométrie désactivée.",
  failed: "Échec de la biométrie.",
  reboot: "Mot de passe requis après un redémarrage",
  age: "Mot de passe requis tous les 14 jours",
  invalidated: "Les empreintes du téléphone ont changé : le mot de passe maître, puis réactivez la biométrie.",
  none: "La biométrie n'est plus activée pour ce coffre.",
  "not-enrolled": "Aucune empreinte ni visage enregistrés sur ce téléphone",
  unavailable: "Ce téléphone n'a pas de biométrie forte",
});

const WINDOWS: Record<keyof typeof ANDROID, string> = translated({
  unlock: "Déverrouiller avec Windows Hello",
  hint: "Empreinte, visage ou code PIN de Windows, au lieu de taper le mot de passe.",
  local: "Le mot de passe reste demandé après un redémarrage, et tous les 14 jours",
  server: "Tant que l'application reste ouverte ; le mot de passe ensuite",
  on: "Windows Hello activé.",
  off: "Windows Hello désactivé.",
  failed: "Échec de Windows Hello.",
  reboot: "Mot de passe requis après un redémarrage",
  age: "Mot de passe requis tous les 14 jours",
  invalidated: "Windows Hello a été réinitialisé : le mot de passe maître, puis réactivez-le.",
  none: "Windows Hello n'est plus activé pour ce coffre.",
  "not-enrolled": "Windows Hello n'est pas configuré sur cet ordinateur",
  unavailable: "Windows Hello n'est pas configuré sur cet ordinateur",
});

/** Les mots de la biométrie, selon le système. */
export function bioText(key: keyof typeof ANDROID): string {
  return (biometricBridge()?.system === "windows" ? WINDOWS : ANDROID)[key];
}

export type BiometricUnlock<T> = { kind: "ok"; value: T } | { kind: "cancel" } | { kind: "password"; message: string };

/** Ce qu'on dit d'une invite qui n'a rien ouvert. */
function failureText(reason: string, message?: string): string {
  switch (reason) {
    case "lockout": return t("Trop d'essais : utilisez le mot de passe maître.");
    case "invalidated": return bioText("invalidated");
    case "none": return bioText("none");
    case "password": return message === "reboot" || message === "age" ? bioText(message) : t("Le mot de passe maître est requis.");
    default: return message ?? bioText("failed");
  }
}

async function openSealed(id: string, subtitle?: string): Promise<BiometricUnlock<Sealed>> {
  const b = biometricBridge();
  if (!b) return { kind: "password", message: failureText("none") };
  const r = await b.unlock(id, subtitle);
  if (!r.ok) {
    if (r.reason === "cancel") return { kind: "cancel" };
    return { kind: "password", message: failureText(r.reason, r.message) };
  }
  const bytes = fromBase64(r.secret);
  try {
    return { kind: "ok", value: JSON.parse(utf8.decode(bytes)) as Sealed };
  } finally {
    bytes.fill(0);
  }
}

/** Rouvre un coffre local par la biométrie. */
export async function unlockLocalWithBiometric(host: LocalHost, path: string, subtitle?: string): Promise<BiometricUnlock<SessionState>> {
  const r = await openSealed(localBiometricId(path), subtitle);
  if (r.kind !== "ok") return r;
  const key = fromBase64(r.value.user_key);
  return { kind: "ok", value: await openLocalWithUserKey(host, path, key) };
}

/** Rouvre un compte du serveur verrouillé (jetons encore valides). */
export async function unlockServerWithBiometric(userId: string, subtitle?: string): Promise<BiometricUnlock<SessionState>> {
  const r = await openSealed(serverBiometricId(userId), subtitle);
  if (r.kind !== "ok") return r;
  const key = fromBase64(r.value.user_key);
  return { kind: "ok", value: await resumeWithUserKey(key, r.value.blobs) };
}

/** L'état d'un coffre vu de l'écran de déverrouillage : `undefined` tant
 * qu'on ne sait pas, `null` sans biométrie ; sinon prête, ou le mot de
 * passe d'abord (et pourquoi). */
export function useBiometricState(id: string | null): { ready: boolean; password?: string } | null | undefined {
  const [state, setState] = useState<{ ready: boolean; password?: string } | null | undefined>(() => (biometricBridge() && id ? undefined : null));
  useEffect(() => {
    const b = biometricBridge();
    if (!b || !id) return;
    let alive = true;
    void Promise.all([b.status(), b.state(id)]).then(([status, s]) => {
      if (!alive) return;
      if (!s.enabled || status !== "ready") setState(null);
      else setState(s.password ? { ready: false, password: bioText(s.password) } : { ready: true });
    }, () => { if (alive) setState(null); });
    return () => { alive = false; };
  }, [id]);
  return state;
}

/** De quoi proposer la biométrie à qui ne l'a pas activée : sous Windows,
 * seulement si Windows Hello est configuré (bien des ordinateurs n'en ont
 * pas, et n'en auront pas). */
export function useBiometricOffer(): boolean {
  const b = biometricBridge();
  const [offer, setOffer] = useState(b?.system === "android");
  useEffect(() => {
    if (b?.system === "windows") void b.status().then((s) => setOffer(s === "ready"), () => {});
  }, [b]);
  return offer;
}

/** Android : l'invite s'ouvre d'elle-même dès que l'écran est visible — et de
 * nouveau en revenant dans l'application. Pas sous Windows : le coffre s'y
 * verrouille aussi pendant qu'on travaille ailleurs, l'invite surgirait par-
 * dessus ; et la caméra rouvrirait aussitôt ce qu'on vient de verrouiller. */
export function useAutoPrompt(ready: boolean, run: () => void): void {
  const asked = useRef(false);
  const latest = useRef(run);
  latest.current = run;
  useEffect(() => {
    if (!ready || biometricBridge()?.system === "windows") return;
    const go = () => {
      if (document.visibilityState === "hidden") {
        asked.current = false;
      } else if (!asked.current) {
        asked.current = true;
        latest.current();
      }
    };
    go();
    document.addEventListener("visibilitychange", go);
    return () => document.removeEventListener("visibilitychange", go);
  }, [ready]);
}

/** Le réglage, pour la session ouverte : `null` là où il n'y en a pas. */
export function useBiometricSetting(session: SessionState): {
  status: "ready" | "not-enrolled" | "unavailable";
  enabled: boolean;
  busy: boolean;
  toggle: () => Promise<string | null>;
} | null {
  const id = biometricId(session);
  const [status, setStatus] = useState<"ready" | "not-enrolled" | "unavailable" | null>(null);
  const [enabled, setEnabled] = useState(false);
  const [busy, setBusy] = useState(false);
  const read = useCallback(() => {
    const b = biometricBridge();
    if (!b || !id) return;
    void Promise.all([b.status(), b.state(id)]).then(([st, s]) => { setStatus(st); setEnabled(s.enabled); }, () => {});
  }, [id]);
  useEffect(() => {
    read();
    // Une empreinte ajoutée dans les réglages du système, entre-temps.
    const onVisible = () => { if (document.visibilityState === "visible") read(); };
    document.addEventListener("visibilitychange", onVisible);
    return () => document.removeEventListener("visibilitychange", onVisible);
  }, [read]);
  const toggle = useCallback(async (): Promise<string | null> => {
    const b = biometricBridge();
    if (!b || !id) return null;
    setBusy(true);
    try {
      if (enabled) {
        await b.disable(id);
        setEnabled(false);
        return null;
      }
      const secret = sealable(session);
      if (!secret) return t("Reconnectez-vous avec le mot de passe maître pour l'activer.");
      const r = await b.enable(id, secret);
      if (r.ok) {
        setEnabled(true);
        return null;
      }
      return r.reason === "cancel" ? null : failureText(r.reason, r.message);
    } finally {
      setBusy(false);
    }
  }, [enabled, id, session]);
  if (!biometricBridge() || !id || status === null) return null;
  return { status, enabled, busy, toggle };
}
