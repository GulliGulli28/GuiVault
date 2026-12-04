import { useState } from "react";
import type { VaultIndex } from "../../lib/entities";
import { emptyApiKey } from "../../lib/items";
import type { ApiKey, Payload } from "../../lib/types";
import { PasswordInput } from "../ui";
import { Field, FormShell, useSeed } from "./common";
import { SecretFooter, SecretHeader } from "./SecretBits";
import { t } from "../../lib/i18n";
import { ReferenceButton, ReferenceHint } from "./ReferencePicker";

/** Une clé d'API, un jeton d'accès, un couple client ID / secret. */
export function ApiKeyForm({ initial, index, defaultGroupId, onSave, onCancel }: {
  initial?: ApiKey;
  index: VaultIndex;
  defaultGroupId?: string | null;
  onSave: (p: Payload) => Promise<void>;
  onCancel: () => void;
}) {
  const [key, setKey] = useState<ApiKey>(useSeed(initial, (p) => (p.kind === "api-key" ? p.apiKey : undefined)) ?? emptyApiKey(defaultGroupId ?? null));
  return (
    <FormShell
      title={initial ? t("Modifier « {0} »", initial.name) : t("Nouvelle clé d'API")}
      onSave={() => onSave({ kind: "api-key", apiKey: { ...key, name: key.name.trim(), service: key.service.trim(), url: key.url.trim(), keyId: key.keyId.trim(), secret: key.secret.trim() } })}
      onCancel={onCancel}
      validate={() => (!key.name.trim() ? t("Le nom est obligatoire.") : !key.secret.trim() ? t("Le secret est vide.") : null)}
    >
      <SecretHeader value={key} onChange={setKey} placeholder={t("Stripe — production, jeton GitHub CI…")} />
      <div className="grid grid-cols-2 gap-2">
        <Field label={t("Service")}>
          <input value={key.service} onChange={(e) => setKey({ ...key, service: e.target.value })} placeholder="GitHub" className="input" />
        </Field>
        <Field label={t("Expire le")}>
          <input type="date" value={key.expiresAt} onChange={(e) => setKey({ ...key, expiresAt: e.target.value })} className="input" />
        </Field>
      </div>
      <Field label="URL" hint={t("La console où la clé se gère, ou l'URL de base de l'API.")}>
        <input value={key.url} onChange={(e) => setKey({ ...key, url: e.target.value })} placeholder="https://github.com/settings/tokens" className="input input-mono" />
      </Field>
      <div>
        <div className="flex items-end gap-1.5">
          <Field label={t("Identifiant")} className="min-w-0 flex-1">
            <input value={key.keyId} onChange={(e) => setKey({ ...key, keyId: e.target.value })} autoComplete="off" className="input input-mono" />
          </Field>
          <ReferenceButton index={index} selfId={key.id} wanted="U" onPick={(keyId) => setKey({ ...key, keyId })} />
        </div>
        <p className="help-text mt-1">{t("La partie publique, s'il y en a une : identifiant de clé, client ID.")}</p>
        <ReferenceHint value={key.keyId} index={index} self={{ kind: "api-key", apiKey: key }} />
      </div>
      <div>
        <div className="flex items-end gap-1.5">
          <Field label={t("Secret")} className="min-w-0 flex-1">
            <PasswordInput value={key.secret} onChange={(secret) => setKey({ ...key, secret })} autoComplete="off" />
          </Field>
          <ReferenceButton index={index} selfId={key.id} wanted="P" onPick={(secret) => setKey({ ...key, secret })} />
        </div>
        <ReferenceHint value={key.secret} index={index} self={{ kind: "api-key", apiKey: key }} />
      </div>
      <Field label={t("Portée")} hint={t("Les droits accordés à la clé.")}>
        <input value={key.scopes} onChange={(e) => setKey({ ...key, scopes: e.target.value })} placeholder="repo, read:org" className="input" />
      </Field>
      <SecretFooter value={key} onChange={setKey} groups={index.groups} />
    </FormShell>
  );
}
