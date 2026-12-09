/** Un lien `otpauth://` ouvert avec GuiVault (Android, « Ouvrir avec » d'un
 * lecteur de QR code — `OtpauthBridge`) : on le prend à l'ouverture et à
 * chaque retour au premier plan, puis on demande où ranger le code 2FA —
 * un identifiant qui y ressemble, un autre, ou un nouveau. Le formulaire
 * s'ouvre pré-rempli ; rien n'est écrit sans « Enregistrer ». */
import { useCallback, useEffect, useMemo, useState } from "react";
import type { PageContext } from "../App";
import { useAllItems, type VaultItem } from "../lib/allItems";
import { newTotpLogin, otpauthOffer, searchLogins, withTotp } from "../lib/otpauthOpen";
import { requestDraft } from "../lib/pendingDraft";
import { otpauthBridge } from "../lib/platform";
import { navigate } from "../lib/route";
import { t } from "../lib/i18n";
import { Modal } from "./ui";
import { IconPlus } from "./ui-icons";
import { IconLogin } from "./secret-icons";

export function OtpauthHost({ ctx }: { ctx: Pick<PageContext, "session" | "error" | "notify"> }) {
  const { items, loading } = useAllItems(ctx.session, ctx.error);
  const [uri, setUri] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const offline = !!ctx.session.offline;
  useEffect(() => {
    // Copie hors ligne : rien ne s'y écrit, le lien attend.
    if (offline) return;
    const take = () => {
      if (document.visibilityState !== "visible") return;
      const next = otpauthBridge()?.take();
      if (next) {
        setQuery("");
        setUri(next);
      }
    };
    take();
    document.addEventListener("visibilitychange", take);
    return () => document.removeEventListener("visibilitychange", take);
  }, [offline]);
  const offer = useMemo(() => (uri && !loading ? otpauthOffer(items, ctx.session.vaults, uri) : null), [uri, loading, items, ctx.session.vaults]);
  useEffect(() => {
    if (uri && !loading && !offer) {
      setUri(null);
      ctx.error(t("Ce lien n'est pas un code 2FA que GuiVault sait lire (seuls les codes TOTP le sont)."));
    }
  }, [uri, loading, offer]); // eslint-disable-line react-hooks/exhaustive-deps
  const close = useCallback(() => setUri(null), []);
  if (!offer) return null;

  const pick = (v: VaultItem) => {
    const draft = withTotp(v, offer.uri);
    if (!draft) return;
    setUri(null);
    requestDraft({ vaultId: v.vault.id, itemId: v.item.id, draft });
    navigate({ page: "vault", id: v.vault.id, item: v.item.id });
    ctx.notify(t("Code 2FA ajouté au formulaire : vérifiez, puis enregistrez."));
  };
  const create = () => {
    if (!offer.vaultId) return;
    setUri(null);
    requestDraft({ vaultId: offer.vaultId, draft: newTotpLogin(offer) });
    navigate({ page: "vault", id: offer.vaultId });
  };
  const found = searchLogins(items, query).filter((v) => !offer.matches.includes(v));
  const row = (v: VaultItem) => {
    const login = v.item.payload.kind === "login" ? v.item.payload.login : null;
    if (!login) return null;
    return (
      <button key={`${v.vault.id}/${v.item.id}`} type="button" onClick={() => pick(v)} className="btn btn-ghost h-auto w-full justify-start gap-2.5 py-2 text-left">
        <IconLogin size={16} className="shrink-0 text-[var(--c-text-muted)]" />
        <span className="flex min-w-0 flex-1 flex-col">
          <span className="truncate">{login.name || login.username}</span>
          <span className="truncate text-[12px] text-[var(--c-text-muted)]">{login.totp ? t("{0} · remplace son code 2FA", login.username) : login.username}</span>
        </span>
      </button>
    );
  };

  return (
    <Modal title={t("Ajouter un code 2FA")} onClose={close}>
      <div className="space-y-3">
        <div className="card flex min-w-0 flex-col py-2 pl-3 pr-3">
          <span className="truncate font-medium">{offer.issuer || t("Service sans nom")}</span>
          {offer.account && <span className="truncate text-[12.5px] text-[var(--c-text-muted)]">{offer.account}</span>}
        </div>
        {offer.matches.length > 0 && (
          <div>
            <span className="field-label">{t("Ajouter à")}</span>
            <div className="space-y-0.5">{offer.matches.map(row)}</div>
          </div>
        )}
        <label className="block">
          <span className="field-label">{offer.matches.length ? t("Un autre identifiant") : t("Ajouter à un identifiant")}</span>
          <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder={t("Chercher un identifiant")} className="input" autoComplete="off" />
        </label>
        {found.length > 0 && <div className="space-y-0.5">{found.map(row)}</div>}
        <div className="flex justify-end gap-2">
          <button type="button" onClick={close} className="btn btn-ghost">{t("Annuler")}</button>
          <button type="button" onClick={create} disabled={!offer.vaultId} className="btn btn-primary"><IconPlus size={14} /> {t("Nouvel identifiant")}</button>
        </div>
      </div>
    </Modal>
  );
}
