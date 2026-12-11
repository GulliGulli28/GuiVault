import type { PageContext } from "../App";
import { bioText, useBiometricSetting } from "../lib/biometric";
import { errorMessage } from "../lib/api";
import { SettingRow } from "./ui";
import { IconFingerprint } from "./secret-icons";

/** « Déverrouiller par biométrie » (Android) ou « avec Windows Hello », pour
 * le coffre ou le compte ouvert (`biometric.ts`). Rien ailleurs. `mobile` :
 * une ligne de l'onglet Réglages, sinon une ligne de Paramètres › Sécurité. */
export function BiometricSetting({ ctx, mobile }: { ctx: Pick<PageContext, "session" | "error" | "notify">; mobile?: boolean }) {
  const bio = useBiometricSetting(ctx.session);
  if (!bio) return null;
  const off = bio.status !== "ready" && !bio.enabled;
  const desc = bioText(off ? (bio.status === "not-enrolled" ? "not-enrolled" : "unavailable") : ctx.session.local ? "local" : "server");
  const toggle = () => void bio.toggle().then((err) => {
    if (err) ctx.error(err);
    else ctx.notify(bioText(bio.enabled ? "off" : "on"));
  }, (e) => ctx.error(errorMessage(e)));
  const control = <button type="button" role="switch" aria-checked={bio.enabled} aria-label={bioText("unlock")} disabled={off || bio.busy} onClick={toggle} className="switch" />;
  if (mobile) {
    return (
      <div className="m-set">
        <IconFingerprint size={18} className="shrink-0 text-[var(--c-text-muted)]" />
        <span className="flex min-w-0 flex-1 flex-col">
          <span>{bioText("unlock")}</span>
          <span className={`text-[13px] ${off ? "text-[var(--c-warn-text)]" : "text-[var(--c-text-muted)]"}`}>{desc}</span>
        </span>
        {control}
      </div>
    );
  }
  return <SettingRow title={bioText("unlock")} desc={desc}>{control}</SettingRow>;
}
