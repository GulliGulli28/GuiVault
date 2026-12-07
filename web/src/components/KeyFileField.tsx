/** Le fichier clé d'un coffre local (`lib/keyFile.ts`, `docs/FORMATS.md`) :
 * choisir un fichier — un fichier clé de KeePass ou de GuiVault, ou
 * n'importe quel fichier qui ne changera jamais —, et, là où l'app sait
 * l'enregistrer (`keyFileBridge`, bureau), en créer un. Rend ses 32 octets
 * par `onChange`, jamais le fichier lui-même. */
import { useState, type FormEvent } from "react";
import { generateKeyFile, KeyFileError, keyFileKey } from "../lib/keyFile";
import { keyFileBridge } from "../lib/platform";
import { errorMessage } from "../lib/api";
import { openLocalKeyFile, setLocalKeyFile, type SessionState } from "../lib/session";
import { InfoTip, Modal, PasswordInput } from "./ui";
import { IconClose, IconPlus, IconUpload } from "./ui-icons";
import { t } from "../lib/i18n";

export function KeyFileField({ value, onChange, create = false, label = t("Fichier clé"), defaultName = "GuiVault.keyx" }: {
  value: Uint8Array | null;
  onChange: (key: Uint8Array | null) => void;
  /** Proposer « Créer un fichier clé » (création du coffre, réglages). */
  create?: boolean;
  label?: string;
  defaultName?: string;
}) {
  const [name, setName] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const bridge = create ? keyFileBridge() : null;

  const choose = async (file: File | undefined) => {
    if (!file) return;
    setError(null);
    try {
      const bytes = new Uint8Array(await file.arrayBuffer());
      const key = keyFileKey(bytes);
      bytes.fill(0);
      setName(file.name);
      onChange(key);
    } catch (e) {
      setError(e instanceof KeyFileError ? t("Ce fichier clé est abîmé : il ne donnerait pas la bonne clé.") : errorMessage(e));
    }
  };

  const generate = async () => {
    if (!bridge) return;
    setBusy(true);
    setError(null);
    const bytes = generateKeyFile();
    try {
      const saved = await bridge.save(defaultName, bytes);
      if (saved) {
        setName(saved);
        onChange(keyFileKey(bytes));
      }
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      bytes.fill(0);
      setBusy(false);
    }
  };

  const clear = () => {
    value?.fill(0);
    setName(null);
    onChange(null);
  };

  return (
    <div role="group" aria-label={label}>
      <span className="field-label flex items-center gap-1.5">
        {label}
        <InfoTip label={t("Fichier clé")} items={[
          { text: t("Le coffre s'ouvre avec le mot de passe et ce fichier, ensemble.") },
          { text: t("Fichier perdu ou modifié = coffre perdu : gardez-en une copie ailleurs."), tone: "warn" },
          { text: t("Les fichiers clés de KeePass conviennent.") },
        ]} />
      </span>
      {value ? (
        <div className="card flex min-w-0 items-center gap-2 py-2 pl-3 pr-1.5">
          <span className="min-w-0 flex-1 truncate text-[13px]">{name ?? t("Fichier clé choisi")}</span>
          <button type="button" onClick={clear} className="btn btn-ghost btn-sm btn-icon" title={t("Retirer")} aria-label={t("Retirer le fichier clé")}><IconClose size={14} /></button>
        </div>
      ) : (
        <div className="flex flex-wrap items-center gap-2">
          <label className="btn btn-secondary btn-sm cursor-pointer">
            <IconUpload size={14} /> {t("Choisir un fichier")}
            <input type="file" aria-label={t("Choisir le fichier clé")} onChange={(e) => { void choose(e.target.files?.[0]); e.target.value = ""; }} className="sr-only" />
          </label>
          {bridge && (
            <button type="button" onClick={() => void generate()} disabled={busy} className="btn btn-ghost btn-sm">
              <IconPlus size={14} /> {t("Créer un fichier clé")}
            </button>
          )}
        </div>
      )}
      {error && <p className="callout callout-danger mt-2">{error}</p>}
    </div>
  );
}

/** Paramètres › Sécurité d'un coffre local : ajouter, changer ou retirer
 * son fichier clé. Le mot de passe maître est demandé (et le fichier actuel,
 * si la session ne l'a pas : coffre ouvert par biométrie). */
export function KeyFileDialog({ session, name, onDone, onClose }: { session: SessionState; name: string; onDone: (message: string) => void; onClose: () => void }) {
  const has = !!session.blobs?.key_file;
  const askCurrent = has && !openLocalKeyFile();
  const [password, setPassword] = useState("");
  const [current, setCurrent] = useState<Uint8Array | null>(null);
  const [next, setNext] = useState<Uint8Array | null>(null);
  const [remove, setRemove] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const submit = async (e: FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await setLocalKeyFile(session, password, remove ? null : next, current);
      onDone(remove ? t("Fichier clé retiré : le mot de passe suffit.") : has ? t("Fichier clé changé.") : t("Fichier clé ajouté."));
      onClose();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal title={has ? t("Fichier clé du coffre") : t("Ajouter un fichier clé")} onClose={onClose}>
      <form onSubmit={submit} className="space-y-3">
        <label className="block"><span className="field-label">{t("Mot de passe maître")}</span><PasswordInput value={password} onChange={setPassword} autoFocus autoComplete="current-password" /></label>
        {askCurrent && <KeyFileField label={t("Fichier clé actuel")} value={current} onChange={setCurrent} />}
        {has && (
          <label className="flex items-center gap-2 text-[13px]">
            <input type="checkbox" checked={remove} onChange={(e) => setRemove(e.target.checked)} />
            {t("Retirer le fichier clé")}
          </label>
        )}
        {!remove && <KeyFileField label={has ? t("Nouveau fichier clé") : t("Fichier clé")} value={next} onChange={setNext} create defaultName={`${name}.keyx`} />}
        {!remove && <p className="callout callout-warn">{t("Gardez une copie du fichier ailleurs : sans lui, le coffre ne s'ouvre plus.")}</p>}
        {error && <p className="callout callout-danger">{error}</p>}
        <div className="flex justify-end gap-2">
          <button type="button" onClick={onClose} className="btn btn-ghost">{t("Annuler")}</button>
          <button type="submit" disabled={busy || !password || (askCurrent && !current) || (!remove && !next)} className={`btn ${remove ? "btn-danger" : "btn-primary"}`}>{busy ? t("Dérivation…") : remove ? t("Retirer") : has ? t("Changer") : t("Ajouter")}</button>
        </div>
      </form>
    </Modal>
  );
}
