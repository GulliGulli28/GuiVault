import type { ReactNode } from "react";
import type { Account } from "../../lib/types";
import { IconAccount } from "../secret-icons";
import { IconClose } from "../ui-icons";
import { Dropdown } from "../ui";
import { t } from "../../lib/i18n";

/** Choisir un compte enregistré du vault (`lib/accounts.ts`) : un menu sous
 * un bouton qu'on fournit. */
function AccountMenu({ accounts, value, onChange, trigger }: { accounts: Account[]; value: string | null; onChange: (a: Account) => void; trigger: (p: { open: boolean; toggle: () => void }) => ReactNode }) {
  return (
    <Dropdown label={t("Comptes enregistrés")} className="w-72" trigger={trigger}>
      {(close) => (
        <>
          <p className="px-3 pb-1 pt-2 text-[11.5px] text-[var(--c-text-muted)]">{t("Reprendre l'utilisateur et le mot de passe de :")}</p>
          {accounts.map((a) => (
            <button key={a.id} type="button" role="menuitemradio" aria-checked={a.id === value} className="menu-item" onClick={() => { close(); onChange(a); }}>
              <IconAccount size={14} />
              <span className="flex min-w-0 flex-1 flex-col text-left">
                <span className="truncate">{a.name}</span>
                {a.username && <span className="truncate font-mono text-[11.5px] text-[var(--c-text-muted)]">{a.username}</span>}
              </span>
            </button>
          ))}
        </>
      )}
    </Dropdown>
  );
}

/** Le bouton collé au champ « Utilisateur » : reprendre un compte
 * enregistré au lieu de saisir. Rien quand le vault n'en a pas. */
export function AccountButton({ accounts, onChange }: { accounts: Account[]; onChange: (a: Account) => void }) {
  if (!accounts.length) return null;
  return (
    <AccountMenu
      accounts={accounts}
      value={null}
      onChange={onChange}
      trigger={({ open, toggle }) => (
        <button type="button" onClick={toggle} aria-expanded={open} aria-haspopup="menu" className={`btn btn-icon ${open ? "btn-toggled" : "btn-secondary"}`} title={t("Reprendre un compte enregistré")} aria-label={t("Reprendre un compte enregistré")}>
          <IconAccount size={15} />
        </button>
      )}
    />
  );
}

/** Relié à un compte : à la place des champs utilisateur et mot de passe,
 * le compte repris, et de quoi en changer ou s'en détacher (la dernière
 * copie reste alors à l'élément, modifiable). */
export function LinkedAccount({ accounts, value, username, usernameLabel, withPassword = true, onChange }: {
  accounts: Account[];
  value: string;
  username: string;
  usernameLabel?: string;
  /** Le mot de passe vient aussi du compte (identifiant, hôte par mot de passe). */
  withPassword?: boolean;
  onChange: (a: Account | null) => void;
}) {
  const account = accounts.find((a) => a.id === value);
  return (
    <div className="flex flex-col gap-1.5">
      <span className="field-label">{withPassword ? t("Utilisateur et mot de passe") : usernameLabel ?? t("Utilisateur")}</span>
      <div className="flex min-w-0 items-center gap-2.5 rounded-lg border border-[var(--c-border)] bg-[var(--c-surface)] px-3 py-2">
        <span className="tile tile-neutral" style={{ "--tile-size": "30px" } as React.CSSProperties}><IconAccount size={16} /></span>
        <span className="flex min-w-0 flex-1 flex-col">
          <span className="truncate text-[13px] font-medium text-[var(--c-text)]">{account ? t("Compte « {0} »", account.name) : t("Compte introuvable dans ce vault")}</span>
          <span className="truncate font-mono text-[12px] text-[var(--c-text-secondary)]">{username || "—"}{withPassword && <span className="font-sans text-[var(--c-text-muted)]"> · ••••••••</span>}</span>
        </span>
        {accounts.length > 0 && (
          <AccountMenu
            accounts={accounts}
            value={value}
            onChange={onChange}
            trigger={({ open, toggle }) => <button type="button" onClick={toggle} aria-expanded={open} aria-haspopup="menu" className="btn btn-ghost btn-sm shrink-0">{t("Changer")}</button>}
          />
        )}
        <button type="button" onClick={() => onChange(null)} className="btn btn-ghost btn-sm btn-icon shrink-0" title={t("Détacher du compte : garder ces valeurs, à modifier ici")} aria-label={t("Détacher du compte")}><IconClose size={12} /></button>
      </div>
      <p className="help-text">{account ? t("Repris du compte : le modifier met cet élément à jour.") : t("Le compte n'est plus dans ce vault : la dernière copie est gardée.")}</p>
    </div>
  );
}
