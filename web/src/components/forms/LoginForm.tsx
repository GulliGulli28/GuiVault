import { useCallback, useState } from "react";
import type { VaultIndex } from "../../lib/entities";
import { emptyLogin, PASSWORD_HISTORY_MAX } from "../../lib/items";
import { canScanQr, decodeQrImage } from "../../lib/qr";
import { parseTotp } from "../../lib/totp";
import type { Account, Login, LoginUri, Payload, UriMatch } from "../../lib/types";
import { GeneratorPanel } from "../GeneratorPanel";
import { PasswordStrength } from "../PasswordStrength";
import { TotpCode } from "../TotpCode";
import { IconCamera, IconDice, IconPasskey } from "../secret-icons";
import { IconClose, IconPlus } from "../ui-icons";
import { FileButton, PasswordInput, formatWhen } from "../ui";
import { Field, FormShell, useSeed } from "./common";
import { AutoTypeFields } from "../AutoType";
import { autoTypeBridge } from "../../lib/platform";
import { useSiteIconSource } from "../SiteIconsSetting";
import { errorMessage } from "../../lib/api";
import { SecretFooter, SecretHeader, SecretIconField } from "./SecretBits";
import { tileInitial } from "../../lib/tiles";
import { AccountButton, LinkedAccount } from "./AccountLink";
import { withAccount, withoutAccount } from "../../lib/accounts";
import { renderIcon, siteOf } from "../../lib/siteIcon";
import { t, translated } from "../../lib/i18n";
import { hasReferences } from "../../lib/references";
import { ReferenceButton, ReferenceHint } from "./ReferencePicker";
import { QrScanner } from "../QrScanner";

/** Un QR code d'inscription TOTP — pas n'importe quel texte qui se lirait
 * comme du base32. */
const isTotpQr = (text: string) => /^otpauth:\/\/totp\//i.test(text.trim()) && !!parseTotp(text);

const MATCH_LABELS: Record<UriMatch, string> = translated({ domain: "domaine", host: "hôte", startsWith: "commence par", exact: "exact", regex: "expression régulière", never: "jamais" });

export function LoginForm({ initial, index, defaultGroupId, onSave, onCancel }: {
  initial?: Login;
  index: VaultIndex;
  defaultGroupId?: string | null;
  onSave: (p: Payload) => Promise<void>;
  onCancel: () => void;
}) {
  const [login, setLogin] = useState<Login>(useSeed(initial, (p) => (p.kind === "login" ? p.login : undefined)) ?? emptyLogin(defaultGroupId ?? null));
  const [showGenerator, setShowGenerator] = useState(false);
  const [qrError, setQrError] = useState<string | null>(null);
  const [scanning, setScanning] = useState(false);
  const closeScanner = useCallback(() => setScanning(false), []);
  const totp = login.totp ? parseTotp(login.totp) : null;
  const account = login.accountId ? index.accounts.find((a) => a.id === login.accountId) : undefined;
  const linkTo = (a: Account | null) => {
    const p: Payload = { kind: "login", login };
    const next = a ? withAccount(p, a) ?? p : withoutAccount(p);
    if (next.kind === "login") setLogin(next.login);
  };

  // Le code, et le service et le compte qu'il nomme là où rien n'est écrit.
  const fromQr = (text: string) => {
    const p = parseTotp(text);
    setLogin((l) => ({ ...l, totp: text, name: l.name || p?.issuer || "", username: l.username || p?.label || "" }));
  };

  const readQr = async (file: Blob | undefined) => {
    if (!file) return;
    setQrError(null);
    try {
      const text = await decodeQrImage(file);
      if (!text || !isTotpQr(text)) setQrError(t("Pas de QR code TOTP lisible dans cette image."));
      else fromQr(text);
    } catch {
      setQrError(t("Image illisible."));
    }
  };

  const save = async () => {
    // Relié : la copie du compte tel qu'il est maintenant.
    const linked = account ? withAccount({ kind: "login", login }, account) : null;
    const base = linked?.kind === "login" ? linked.login : login;
    const out: Login = { ...base, name: login.name.trim(), username: base.username.trim(), uris: login.uris.filter((u) => u.uri.trim()).map((u) => ({ ...u, uri: u.uri.trim() })), totp: login.totp?.trim() || null };
    // Une fenêtre associée sans titre ne correspondrait à rien.
    if (out.autoType?.windows) {
      const windows = out.autoType.windows.filter((w) => w.title.trim()).map((w) => ({ ...w, title: w.title.trim() }));
      out.autoType = { ...out.autoType, windows: windows.length ? windows : undefined };
      if (!out.autoType.windows) delete out.autoType.windows;
    }
    // Un mot de passe remplacé passe dans l'historique, borné aux dix
    // derniers — le format de Bitwarden, qu'on relit et réexporte.
    // Un autre site : son icône sera reprise (`lib/siteIcon.ts`).
    // (Sauf une icône choisie pendant cette modification.)
    if (initial && out.favicon && out.favicon === initial.favicon && siteOf(initial) !== siteOf(out)) delete out.favicon;
    // Relié avant : l'historique est celui du compte, pas de l'identifiant.
    if (initial && initial.password && initial.password !== out.password && !initial.accountId) {
      out.passwordHistory = [{ password: initial.password, changedAt: new Date().toISOString() }, ...login.passwordHistory].slice(0, PASSWORD_HISTORY_MAX);
    }
    await onSave({ kind: "login", login: out });
  };

  const setUri = (i: number, patch: Partial<LoginUri>) => setLogin({ ...login, uris: login.uris.map((u, j) => (j === i ? { ...u, ...patch } : u)) });

  return (
    <FormShell title={initial ? t("Modifier « {0} »", initial.name) : t("Nouvel identifiant")} onSave={save} onCancel={onCancel} validate={() => (login.name.trim() ? login.totp && !totp ? t("Le secret TOTP ne se lit pas (URI otpauth:// ou base32 attendu).") : null : t("Le nom est obligatoire."))}>
      <SecretHeader value={login} onChange={setLogin} placeholder={t("GitHub, banque, Wi-Fi…")} />
      {login.accountId ? <LinkedAccount accounts={index.accounts} value={login.accountId} username={login.username} onChange={linkTo} /> : (
        <>
          <div className="flex items-end gap-1.5">
            <Field label={t("Utilisateur")} className="min-w-0 flex-1">
              <input value={login.username} onChange={(e) => setLogin({ ...login, username: e.target.value })} autoComplete="off" className="input input-mono" />
            </Field>
            <AccountButton accounts={index.accounts} onChange={linkTo} />
            <ReferenceButton index={index} selfId={login.id} wanted="U" onPick={(username) => setLogin({ ...login, username })} />
          </div>
          <ReferenceHint value={login.username} index={index} self={{ kind: "login", login }} />
          <div>
            <div className="flex items-end gap-1.5">
              <Field label={t("Mot de passe")} className="min-w-0 flex-1">
                <PasswordInput value={login.password} onChange={(password) => setLogin({ ...login, password })} autoComplete="new-password" />
              </Field>
              <button type="button" onClick={() => setShowGenerator((g) => !g)} aria-pressed={showGenerator} className={`btn btn-icon ${showGenerator ? "btn-toggled" : "btn-secondary"}`} title={t("Générer un mot de passe")} aria-label={t("Générer un mot de passe")}><IconDice size={14} /></button>
              <ReferenceButton index={index} selfId={login.id} wanted="P" onPick={(password) => setLogin({ ...login, password })} />
            </div>
            <ReferenceHint value={login.password} index={index} self={{ kind: "login", login }} />
            {!hasReferences(login.password) && <PasswordStrength password={login.password} className="mt-1" />}
            {showGenerator && (
              <div className="card mt-2 p-3">
                <GeneratorPanel compact onUse={(v) => { setLogin({ ...login, password: v }); setShowGenerator(false); }} />
              </div>
            )}
          </div>
        </>
      )}

      <Field group label={t("Sites (URI)")} hint={t("Le premier s'affiche dans la liste ; la correspondance guide le remplissage.")}>
        <div className="space-y-1">
          {login.uris.map((u, i) => (
            <div key={i} className="grid grid-cols-[1fr_auto_auto] items-center gap-1">
              <input value={u.uri} onChange={(e) => setUri(i, { uri: e.target.value })} placeholder="https://example.com" aria-label={t("Site {0}", i + 1)} className="input input-mono" />
              <select value={u.match ?? ""} onChange={(e) => setUri(i, { match: (e.target.value || null) as UriMatch | null })} aria-label={t("Correspondance du site {0}", i + 1)} className="input w-auto">
                <option value="">{t("par défaut")}</option>
                {(Object.keys(MATCH_LABELS) as UriMatch[]).map((m) => <option key={m} value={m}>{MATCH_LABELS[m]}</option>)}
              </select>
              <button type="button" onClick={() => setLogin({ ...login, uris: login.uris.filter((_, j) => j !== i) })} aria-label={t("Retirer le site")} className="btn btn-ghost btn-sm btn-icon hover:text-[var(--c-danger)]"><IconClose size={11} /></button>
            </div>
          ))}
          <button type="button" onClick={() => setLogin({ ...login, uris: [...login.uris, { uri: "", match: null }] })} className="btn btn-secondary btn-sm"><IconPlus size={11} /> {t("Ajouter un site")}</button>
        </div>
      </Field>

      <SiteIconField
        login={login}
        onChange={(favicon) => { const { favicon: _, ...rest } = login; setLogin(favicon ? { ...rest, favicon } : rest); }}
        onIcon={(icon) => { const { icon: _, ...rest } = login; setLogin(icon ? { ...rest, icon } : rest); }}
      />

      <Field label={t("Secret TOTP")} hint={t("Lien otpauth://, secret base32 ou image du QR code (Ctrl+V).")}>
        <input
          value={login.totp ?? ""}
          onChange={(e) => setLogin({ ...login, totp: e.target.value || null })}
          onPaste={(e) => { const f = Array.from(e.clipboardData.files).find((x) => x.type.startsWith("image/")); if (f) { e.preventDefault(); void readQr(f); } }}
          placeholder="otpauth://totp/…?secret=…"
          autoComplete="off"
          spellCheck={false}
          className="input input-mono"
        />
        {totp && <div className="mt-1.5"><TotpCode secret={login.totp!} compact /></div>}
        <div className="mt-1.5 flex flex-wrap items-center gap-2">
          {canScanQr() && (
            <button type="button" onClick={() => { setQrError(null); setScanning(true); }} className="btn btn-secondary btn-sm">
              <IconCamera size={14} /> {t("Scanner le QR code")}
            </button>
          )}
          <FileButton label={t("Image du QR code")} accept="image/*" onFile={(f) => void readQr(f)} />
        </div>
        {qrError && <p className="help-text text-[var(--c-danger)]">{qrError}</p>}
        {scanning && (
          <QrScanner
            title={t("Scanner le QR code 2FA")}
            accept={isTotpQr}
            rejected={t("Ce QR code n'est pas un code 2FA (otpauth://totp).")}
            onResult={(text) => { setScanning(false); fromQr(text); }}
            onClose={closeScanner}
          />
        )}
      </Field>

      {login.passkeys.length > 0 && (
        <Field group label={t("Passkeys")}>
          <div className="space-y-1">
            {login.passkeys.map((k, i) => (
              <div key={k.credentialId} className="flex items-center gap-2 rounded-md border border-[var(--c-border)] px-2 py-1.5 text-[12px]">
                <IconPasskey size={13} className="shrink-0 text-[var(--c-text-muted)]" />
                <span className="min-w-0 flex-1 truncate text-[var(--c-text)]">{k.rpName || k.rpId}{k.userName ? ` — ${k.userName}` : ""} <span className="text-[var(--c-text-faint)]">· {formatWhen(k.createdAt)}</span></span>
                <button type="button" onClick={() => setLogin({ ...login, passkeys: login.passkeys.filter((_, j) => j !== i) })} aria-label={t("Retirer la passkey")} className="btn btn-ghost btn-sm btn-icon hover:text-[var(--c-danger)]"><IconClose size={11} /></button>
              </div>
            ))}
          </div>
          <p className="help-text mt-1">{t("Une passkey se crée depuis l'extension ou Guiterm.")}</p>
        </Field>
      )}

      {autoTypeBridge() && <AutoTypeFields value={login.autoType} onChange={(autoType) => setLogin({ ...login, autoType })} />}
      <SecretFooter value={login} onChange={setLogin} groups={index.groups} withoutIcon />
    </FormShell>
  );
}

/** L'icône du site (`lib/siteIcon.ts`) : une image choisie (partout), ou
 * demandée au site là où l'on sait le contacter (application, popup de
 * l'extension) — le web ne le peut pas, et le serveur ne le fait jamais. */
function SiteIconField({ login, onChange, onIcon }: { login: Login; onChange: (favicon: string | null) => void; onIcon: (icon: string | undefined) => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const source = useSiteIconSource();
  const site = siteOf(login);
  const fromFile = async (file: File | undefined) => {
    if (!file) return;
    setError(null);
    const icon = await renderIcon(new Uint8Array(await file.arrayBuffer()), file.type).catch(() => null);
    if (icon) onChange(icon);
    else setError(t("Image illisible, ou plus petite que 16 pixels."));
  };
  const fromSite = async () => {
    if (!source || !site) return;
    setBusy(true);
    setError(null);
    try {
      const icon = await source(site);
      if (icon) onChange(icon);
      else setError(t("Pas d'icône lisible sur {0}.", site));
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Field group label={t("Icône")} hint={source === null ? t("Ce serveur ne récupère pas les icônes : une image à choisir, ou l'application ou l'extension GuiVault (réglage « Icônes des sites »).") : undefined}>
      <SecretIconField
        value={login.icon}
        onChange={onIcon}
        fallback={login.favicon ? <span className="flex h-full w-full items-center justify-center rounded-md bg-[#f4f5f7]"><img src={login.favicon} width={18} height={18} className="object-contain" alt="" /></span> : <span className="text-[12px] font-semibold">{tileInitial(login.name || "?")}</span>}
      />
      <div className="mt-2 flex flex-wrap items-center gap-2">
        <span className="text-[12.5px] text-[var(--c-text-muted)]">{login.icon ? t("Image du site, si l'icône est retirée :") : t("Image du site :")}</span>
        {login.favicon
          ? <span className="tile tile-favicon" style={{ "--tile-size": "28px" } as React.CSSProperties}><img src={login.favicon} alt={t("Icône du site")} /></span>
          : <span className="text-[12.5px] text-[var(--c-text-faint)]">{t("aucune")}</span>}
        {source && site && <button type="button" onClick={() => void fromSite()} disabled={busy} className="btn btn-secondary btn-sm">{busy ? t("Récupération…") : t("Récupérer depuis le site")}</button>}
        <FileButton label={t("Choisir une image")} accept="image/*" onFile={(f) => void fromFile(f)} />
        {login.favicon && <button type="button" onClick={() => onChange(null)} className="btn btn-ghost btn-sm">{t("Retirer l'image")}</button>}
      </div>
      {error && <p className="help-text text-[var(--c-danger)]">{error}</p>}
    </Field>
  );
}
