/** L'écran d'une session verrouillée (`docs/DEVERROUILLAGE.md`) : les jetons
 * sont là, les clés non. On rouvre avec une passkey de l'extension, le PIN
 * ou le mot de passe maître — sans second facteur, la session du serveur
 * continue. « Se déconnecter » ferme tout. */
import { useEffect, useRef, useState, type FormEvent } from "react";
import { errorMessage } from "../../src/lib/api";
import type { SessionState } from "../../src/lib/session";
import { personInitials } from "../../src/lib/tiles";
import { InfoTip, PasswordInput, SettingRow } from "../../src/components/ui";
import { PIN_MIN_LENGTH, validPin } from "../../src/lib/unlockKeys";
import { verifyMasterPassword } from "../../src/lib/reprompt";
import { IconLock } from "../../src/components/ui-icons";
import { IconPasskey } from "../../src/components/secret-icons";
import { locale, t } from "../../src/lib/i18n";
import { findPasskeyUnlock, loadPinSetting, type LockedSession, type LockReason, type PasskeyUnlock } from "./store";
import { inToolbarPopup, openDetached } from "./detached";
import { enrollAccountPasskey, enrollPasskey, extensionPasskeysSupported, forgetPasskey, hasPin, removePin, setPin as definePin, unlockWithPassword, unlockWithPasskey, unlockWithPin } from "./unlockFlow";

/** `auto` : la fenêtre détachée, ouverte pour la passkey, la demande tout de
 * suite (`detached.ts`). */
export function UnlockView({ locked, reason, auto, onSession, onSignOut }: { locked: LockedSession; reason: LockReason | null; auto?: boolean; onSession: (state: SessionState) => Promise<void>; onSignOut: () => Promise<void> }) {
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [hasPasskey, setHasPasskey] = useState(false);
  /** Le PIN est armé pour cette session ; `usePin` : c'est lui qu'on tape. */
  const [pinArmed, setPinArmed] = useState(false);
  const [usePin, setUsePin] = useState(false);
  const [pin, setPin] = useState("");

  const refresh = () => {
    if (extensionPasskeysSupported()) void findPasskeyUnlock(locked.serverUrl, locked.user.id).then((p) => setHasPasskey(!!p));
    void hasPin(locked).then((armed) => {
      setPinArmed(armed);
      if (!armed) setUsePin(false);
    });
  };
  useEffect(() => {
    void hasPin(locked).then((armed) => {
      setPinArmed(armed);
      setUsePin(armed);
    });
    if (extensionPasskeysSupported()) void findPasskeyUnlock(locked.serverUrl, locked.user.id).then((p) => setHasPasskey(!!p));
  }, [locked]);

  const run = async (label: string, open: () => Promise<SessionState>) => {
    setError(null);
    setBusy(label);
    try {
      await onSession(await open());
    } catch (err) {
      setError(err instanceof DOMException && err.name === "NotAllowedError" ? t("Passkey : annulé, ou refusé par le navigateur.") : errorMessage(err));
      // Une passkey ou un PIN perdus en route ne se proposent plus.
      refresh();
    } finally {
      setBusy(null);
    }
  };

  // Depuis le popup de la barre d'outils, la passkey se demande dans une
  // fenêtre à part : la fenêtre du système fermerait le popup.
  const withPasskey = () => {
    if (inToolbarPopup()) void openDetached("unlock-passkey");
    else void run(t("Passkey…"), () => unlockWithPasskey(locked));
  };
  const autoTried = useRef(false);
  useEffect(() => {
    if (!auto || !hasPasskey || autoTried.current) return;
    autoTried.current = true;
    withPasskey();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [auto, hasPasskey]);

  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (usePin) void run(t("Vérification…"), () => unlockWithPin(locked, pin)).then(() => setPin(""));
    else void run(t("Dérivation de la clé…"), () => unlockWithPassword(locked, password));
  };

  return (
    <form onSubmit={submit} className="flex min-h-0 flex-1 flex-col">
      <div className="sidebar-scroll flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-7 pb-5 pt-5">
        <div>
          <h1 className="text-[20px] font-semibold tracking-[-0.015em]">{t("Déverrouiller")}</h1>
          <p className="page-sub">{reason === "timeout" ? t("Verrouillé après inactivité.") : t("Verrouillé.")}</p>
        </div>
        <div className="card flex min-w-0 items-center gap-3 px-3 py-2.5">
          <span className="tile h-[34px] w-[34px] rounded-full text-[12px]" style={{ "--tile-h": 238 } as React.CSSProperties}>{personInitials(locked.user.email)}</span>
          <span className="flex min-w-0 flex-1 flex-col">
            <span className="truncate font-medium">{locked.user.email}</span>
            <span className="truncate text-[12.5px] text-[var(--c-text-muted)]">{locked.serverUrl.replace(/^https?:\/\//, "")}</span>
          </span>
        </div>
        {hasPasskey && (
          <button type="button" onClick={withPasskey} disabled={busy !== null} className="btn btn-primary btn-lg w-full gap-2">
            <IconPasskey size={16} /> {t("Déverrouiller avec une passkey")}
          </button>
        )}
        {usePin ? (
          <label className="block">
            <span className="field-label">{t("Code PIN")}</span>
            <PasswordInput value={pin} onChange={setPin} autoFocus={!hasPasskey} autoComplete="off" />
          </label>
        ) : (
          <label className="block">
            <span className="field-label">{t("Mot de passe maître")}</span>
            <PasswordInput value={password} onChange={setPassword} autoFocus={!hasPasskey} autoComplete="current-password" />
          </label>
        )}
        {error && <p className="callout callout-danger">{error}</p>}
        <button type="submit" disabled={!(usePin ? pin : password) || busy !== null} className={`btn ${hasPasskey ? "btn-secondary" : "btn-primary"} btn-lg w-full`}>{busy ?? t("Déverrouiller")}</button>
        {pinArmed && (
          <button type="button" onClick={() => { setUsePin(!usePin); setError(null); }} disabled={busy !== null} className="btn btn-ghost w-full">
            {usePin ? t("Utiliser le mot de passe maître") : t("Utiliser le code PIN")}
          </button>
        )}
        <button type="button" onClick={() => void onSignOut()} disabled={busy !== null} className="btn btn-ghost w-full">{t("Se déconnecter")}</button>
      </div>
      <footer className="flex min-h-[36px] shrink-0 items-center gap-2 border-t border-[var(--c-border)] px-3.5 text-[12px] text-[var(--c-text-muted)]">
        <IconLock size={13} />
        <span className="min-w-0 flex-1 truncate">{t("Session ouverte, clés effacées")}</span>
      </footer>
    </form>
  );
}

/** Réglages › Sécurité : la passkey qui rouvre cette extension. Seulement
 * pour un compte du serveur (un coffre local se rouvre par l'application). */
export function UnlockSettings({ state, serverUrl, say, enroll, onEnrolled }: { state: SessionState; serverUrl: string; say: (m: string) => void; enroll?: boolean; onEnrolled?: () => void }) {
  const [entry, setEntry] = useState<PasskeyUnlock | null>(null);
  // `enroll` : la fenêtre détachée, ouverte pour ajouter la passkey.
  const [asking, setAsking] = useState(!!enroll);
  /** Où est la passkey : une propre à l'extension (cet ordinateur, une clé
   * USB), ou une du compte, lue par la page du serveur (un téléphone). */
  const [where, setWhere] = useState<"device" | "account">("device");
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const supported = extensionPasskeysSupported();

  useEffect(() => {
    void findPasskeyUnlock(serverUrl, state.user.id).then(setEntry);
  }, [serverUrl, state.user.id]);

  const add = async (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    setBusy(true);
    try {
      const v = await verifyMasterPassword(state, password);
      if (v !== "ok") throw new Error(v === "wrong" ? t("Mot de passe maître incorrect.") : t("Session à rouvrir avec le mot de passe maître d'abord."));
      setEntry(where === "account" ? await enrollAccountPasskey(state, serverUrl) : await enrollPasskey(state, serverUrl));
      setAsking(false);
      setPassword("");
      say(t("Passkey ajoutée : elle rouvre GuiVault ici."));
      onEnrolled?.();
    } catch (err) {
      setError(err instanceof DOMException && err.name === "NotAllowedError" ? t("Création annulée, ou refusée par le navigateur.") : errorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  const remove = async () => {
    await forgetPasskey(serverUrl, state.user.id);
    setEntry(null);
    say(t("Passkey retirée de cette extension."));
  };

  return (
    <>
      <SettingRow
        title={t("Déverrouiller avec une passkey")}
        desc={!supported ? t("Ce navigateur ne le permet pas.") : entry ? (entry.relay ? t("Passkey du compte, ajoutée le {0}.", new Date(entry.createdAt).toLocaleDateString(locale())) : t("Ajoutée le {0}.", new Date(entry.createdAt).toLocaleDateString(locale()))) : t("Windows Hello, Touch ID, une clé de sécurité ou un téléphone.")}
      >
        {supported && (entry
          ? <button type="button" onClick={() => void remove()} className="btn btn-secondary">{t("Retirer")}</button>
          : !asking && <button type="button" onClick={() => { if (inToolbarPopup()) void openDetached("enroll-passkey"); else setAsking(true); }} className="btn btn-secondary">{t("Ajouter")}</button>)}
      </SettingRow>
      {asking && !entry && (
        <form onSubmit={add} className="flex flex-col gap-2.5 border-t border-[var(--c-border)] px-3.5 py-3">
          <div className="segmented flex w-full" role="radiogroup" aria-label={t("Où est la passkey")}>
            <button type="button" role="radio" aria-checked={where === "device"} data-active={where === "device"} onClick={() => setWhere("device")} className="flex-1">{t("Cet appareil ou une clé")}</button>
            <button type="button" role="radio" aria-checked={where === "account"} data-active={where === "account"} onClick={() => setWhere("account")} className="flex-1">{t("Téléphone")}</button>
          </div>
          {where === "account" && <span className="text-[12px] text-[var(--c-text-muted)]">{t("Une passkey du compte, ajoutée dans l'interface web.")}</span>}
          <label htmlFor="unlock-passkey-password" className="field-label">{t("Mot de passe maître")}</label>
          <PasswordInput id="unlock-passkey-password" value={password} onChange={setPassword} autoFocus autoComplete="current-password" />
          {error && <p className="callout callout-danger">{error}</p>}
          <div className="flex justify-end gap-2">
            <button type="button" onClick={() => { setAsking(false); setPassword(""); setError(null); }} className="btn btn-ghost">{t("Annuler")}</button>
            <button type="submit" disabled={!password || busy} className="btn btn-primary">{busy ? t("Passkey…") : t("Continuer")}</button>
          </div>
        </form>
      )}
    </>
  );
}

/** Réglages › Sécurité : le code PIN de cette extension (`docs/DEVERROUILLAGE.md`,
 * étape 3). Mot de passe maître redemandé pour le définir. */
export function PinSettings({ state, serverUrl, say }: { state: SessionState; serverUrl: string; say: (m: string) => void }) {
  const [defined, setDefined] = useState(false);
  const [asking, setAsking] = useState(false);
  const [password, setPassword] = useState("");
  const [pin, setPinValue] = useState("");
  const [confirm, setConfirm] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    void loadPinSetting(serverUrl, state.user.id).then((p) => setDefined(!!p));
  }, [serverUrl, state.user.id]);

  const close = () => {
    setAsking(false);
    setPassword("");
    setPinValue("");
    setConfirm("");
    setError(null);
  };

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    if (!validPin(pin)) return setError(t("Au moins {0} caractères.", PIN_MIN_LENGTH));
    if (pin !== confirm) return setError(t("Les deux saisies diffèrent."));
    setBusy(true);
    try {
      const v = await verifyMasterPassword(state, password);
      if (v !== "ok") throw new Error(v === "wrong" ? t("Mot de passe maître incorrect.") : t("Session à rouvrir avec le mot de passe maître d'abord."));
      await definePin(state, serverUrl, pin);
      setDefined(true);
      close();
      say(t("Code PIN défini : il rouvre GuiVault ici, cinq essais au plus."));
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  const remove = async () => {
    await removePin(state, serverUrl);
    setDefined(false);
    say(t("Code PIN retiré de cette extension."));
  };

  return (
    <>
      <SettingRow
        title={<>{t("Déverrouiller avec un code PIN")} <InfoTip label={t("Comment le PIN est protégé")} items={[
          { text: t("Le serveur garde une part de la clé, qui n'ouvre rien seule : sans elle, le PIN ne se devine pas hors ligne."), tone: "ok" },
          { text: t("Cinq mauvais essais l'effacent : le mot de passe maître le réarme."), tone: "ok" },
          { text: t("Après un redémarrage du navigateur, la connexion complète d'abord."), tone: "warn" },
        ]} /></>}
        desc={defined ? t("Défini.") : t("Au moins {0} caractères, chiffres ou phrase.", PIN_MIN_LENGTH)}
      >
        {defined
          ? <button type="button" onClick={() => void remove()} className="btn btn-secondary">{t("Retirer")}</button>
          : !asking && <button type="button" onClick={() => setAsking(true)} className="btn btn-secondary">{t("Définir")}</button>}
      </SettingRow>
      {asking && !defined && (
        <form onSubmit={submit} className="flex flex-col gap-2.5 border-t border-[var(--c-border)] px-3.5 py-3">
          <label htmlFor="pin-password" className="field-label">{t("Mot de passe maître")}</label>
          <PasswordInput id="pin-password" value={password} onChange={setPassword} autoFocus autoComplete="current-password" />
          <label htmlFor="pin-new" className="field-label">{t("Code PIN")}</label>
          <PasswordInput id="pin-new" value={pin} onChange={setPinValue} autoComplete="off" />
          <label htmlFor="pin-confirm" className="field-label">{t("Confirmer")}</label>
          <PasswordInput id="pin-confirm" value={confirm} onChange={setConfirm} autoComplete="off" />
          {error && <p className="callout callout-danger">{error}</p>}
          <div className="flex justify-end gap-2">
            <button type="button" onClick={close} className="btn btn-ghost">{t("Annuler")}</button>
            <button type="submit" disabled={!password || !pin || !confirm || busy} className="btn btn-primary">{busy ? t("Vérification…") : t("Définir")}</button>
          </div>
        </form>
      )}
    </>
  );
}
