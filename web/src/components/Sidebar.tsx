import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { PageContext } from "../App";
import { navigate, routeHash, type Route } from "../lib/route";
import type { VaultView } from "../lib/session";
import { healthSummary, useAllItems } from "../lib/allItems";
import { tagCounts } from "../lib/tags";
import { personInitials } from "../lib/tiles";
import { useVaultColors, vaultColor } from "../lib/vaultColors";
import { supports } from "../lib/api";
import { coffreName } from "../lib/localHost";
import { systemBridge } from "../lib/platform";
import { ROLE_LABELS } from "../lib/types";
import { IconDice, IconHome, IconLifebuoy, IconLink, IconLogout, IconPulse, IconShieldClock, IconUsers } from "./secret-icons";
import { IconBell, IconDatabase, IconLock, IconPlus, IconSearch, IconSettings } from "./ui-icons";
import { Logo } from "./Logo";
import { NewVaultDialog } from "./NewVault";
import { NARROW, TOUCH, useMediaQuery } from "../hooks/useMediaQuery";
import { t } from "../lib/i18n";

/** Les étiquettes montrées avant « Toutes ». */
const TAGS_SHOWN = 8;

/** La barre latérale (`docs/DESIGN.md`) : l'accueil, les coffres avec leur
 * pastille et leur nombre d'éléments, les outils, la sécurité ; en pied, le
 * compte, les paramètres et « Verrouiller ». */
export function Sidebar({ ctx, route, onLogout, onLock, onSearch, width }: { ctx: PageContext; route: Route; onLogout: () => void; onLock: () => void; onSearch: () => void; width: number }) {
  const { session } = ctx;
  // Un coffre local (l'app) : ni invitations ni liens, pas d'e-mail — son nom.
  const local = session.local;
  const [creating, setCreating] = useState(false);
  const closeCreating = useCallback(() => setCreating(false), []);
  const colors = useVaultColors();
  const { items, counts } = useAllItems(session, ctx.error);
  const tags = useMemo(() => tagCounts(items.map((i) => i.item.payload)), [items]);
  const [allTags, setAllTags] = useState(false);
  const totpCount = useMemo(() => items.filter((x) => x.item.payload.kind === "login" && x.item.payload.login.totp).length, [items]);
  const health = useMemo(() => healthSummary(items), [items]);
  // Étroit : le tiroir est ouvert pour une page ; en changer (lien, palette,
  // retour arrière) le referme sans rien d'autre à faire.
  const here = routeHash(route);
  const [openAt, setOpenAt] = useState<string | null>(null);
  const open = openAt === here;
  const setOpen = (o: boolean) => setOpenAt(o ? here : null);
  const narrow = useMediaQuery(NARROW);
  const touch = useMediaQuery(TOUCH);
  const menuButton = useRef<HTMLButtonElement>(null);
  const drawer = useRef<HTMLElement>(null);
  // Ouvert : le focus y entre, Échap le referme et le rend au bouton.
  useEffect(() => {
    if (!open || !narrow) return;
    drawer.current?.querySelector<HTMLElement>("a, button")?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      setOpenAt(null);
      menuButton.current?.focus();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, narrow]);
  const activeVault = route.page === "vault" || route.page === "vault-settings" || route.page === "vault-tools" || route.page === "vault-trash" ? route.id : null;

  const go = (r: Route) => {
    navigate(r);
    setOpen(false);
  };

  const nav = (r: Route, active: boolean, icon: React.ReactNode, label: string, extra?: React.ReactNode) => (
    <a
      key={routeHash(r)}
      href={routeHash(r)}
      onClick={(e) => { e.preventDefault(); go(r); }}
      data-active={active ? "true" : undefined}
      aria-current={active ? "page" : undefined}
      className="nav-item"
    >
      {icon}
      <span className="min-w-0 flex-1 truncate">{label}</span>
      {extra}
    </a>
  );
  const vaultRow = (v: VaultView, sub?: React.ReactNode) => nav(
    { page: "vault", id: v.id },
    activeVault === v.id,
    <span className="vdot" style={{ background: vaultColor(v.id, v.kind === "personal", colors) }} />,
    v.name,
    <>
      {sub}
      {counts[v.id] !== undefined && <span className="shrink-0 text-[12px] tabular-nums text-[var(--c-text-muted)]">{counts[v.id]}</span>}
    </>,
  );
  const label = (text: string, action?: React.ReactNode) => (
    <div className="flex h-7 items-center justify-between px-2.5 text-[12px] font-medium text-[var(--c-text-muted)]">
      <span>{text}</span>
      {action}
    </div>
  );
  const name = local ? coffreName(local.path) : session.user.email;

  const list = (
    <div className="flex h-full flex-col gap-4 px-3 pb-3 pt-4">
      {/* Le logo ramène à l'accueil. */}
      <a
        href={routeHash({ page: "home" })}
        onClick={(e) => { e.preventDefault(); go({ page: "home" }); }}
        className="flex items-center gap-2.5 px-1.5 text-[var(--c-text)]"
        title={t("Accueil")}
      >
        <Logo size={28} />
        <span className="text-[15.5px] font-semibold tracking-[-0.01em]">{t("GuiVault")}</span>
      </a>
      <button onClick={() => { setOpen(false); onSearch(); }} className="flex h-9 min-w-0 items-center gap-2.5 rounded-[9px] border border-[var(--c-border)] bg-[var(--c-surface)] px-2.5 text-left text-[13px] text-[var(--c-text-muted)] hover:border-[var(--c-border-strong)]" title={t("Rechercher dans tous les vaults")}>
        <IconSearch size={14} />
        <span className="min-w-0 flex-1 truncate">{t("Rechercher partout")}</span>
        {!touch && <span className="kbd">{t("Ctrl K")}</span>}
      </button>

      <div className="sidebar-scroll -mx-1 flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-1">
        <nav aria-label={t("Général")} className="flex flex-col gap-0.5">
          {nav({ page: "home" }, route.page === "home", <IconHome size={16} />, t("Accueil"))}
          {supports("myInvitations") && session.invitations.length > 0 && nav({ page: "invitations" }, route.page === "invitations", <IconBell size={16} />, t("Invitations"), <span className="tag tag-accent">{session.invitations.length}</span>)}
        </nav>

        <nav aria-label={t("Coffres")} className="flex flex-col gap-0.5">
          {label(t("Coffres"), <button onClick={() => setCreating(true)} className="btn btn-ghost btn-sm btn-icon -mr-1.5 h-6 w-6" title={local ? t("Nouveau vault") : t("Nouveau vault partagé")} aria-label={local ? t("Nouveau vault") : t("Nouveau vault partagé")}><IconPlus size={13} /></button>)}
          {session.vaults.map((v) => vaultRow(v, v.kind !== "personal" && !local ? <span title={t("Partagé · {0}", ROLE_LABELS[v.role])} className="flex shrink-0 text-[var(--c-text-muted)]"><IconUsers size={14} /></span> : undefined))}
        </nav>

        {/* Les vaults qu'un accès d'urgence nous remet : à part, en lecture. */}
        {session.emergencyVaults.length > 0 && (
          <nav aria-label={t("Confiés")} className="flex flex-col gap-0.5">
            {label(t("Confiés"))}
            {session.emergencyVaults.map((v) => vaultRow(v, <span title={t("Confié par {0}, en lecture seule", v.emergency?.grantor ?? "")} className="flex shrink-0 text-[var(--c-text-muted)]"><IconLifebuoy size={13} /></span>))}
          </nav>
        )}

        {/* Les étiquettes de tous les vaults, comme 1Password : une page par
            étiquette ; au-delà de huit, repliées. */}
        {tags.length > 0 && (
          <nav aria-label={t("Étiquettes")} className="flex flex-col gap-0.5">
            {label(t("Étiquettes"), tags.length > TAGS_SHOWN ? <button onClick={() => setAllTags((v) => !v)} className="btn btn-ghost btn-sm -mr-1.5 h-6 px-1.5 text-[11.5px]" aria-expanded={allTags}>{allTags ? t("Moins") : t("Toutes ({0})", tags.length)}</button> : undefined)}
            {(allTags ? tags : tags.slice(0, TAGS_SHOWN)).map((c) => nav(
              { page: "tag", tag: c.tag },
              route.page === "tag" && route.tag.toLowerCase() === c.tag.toLowerCase(),
              <span aria-hidden="true" className="flex w-4 shrink-0 justify-center text-[14px] text-[var(--c-text-muted)]">#</span>,
              c.tag,
              <span className="shrink-0 text-[12px] tabular-nums text-[var(--c-text-muted)]">{c.count}</span>,
            ))}
          </nav>
        )}

        <nav aria-label={t("Outils")} className="flex flex-col gap-0.5">
          {label(t("Outils"))}
          {nav({ page: "generator" }, route.page === "generator", <IconDice size={16} />, t("Générateur"))}
          {nav({ page: "totp" }, route.page === "totp", <IconShieldClock size={16} />, t("Codes 2FA"), totpCount > 0 ? <span className="shrink-0 text-[12px] tabular-nums text-[var(--c-text-muted)]">{totpCount}</span> : undefined)}
          {supports("sends") && nav({ page: "sends" }, route.page === "sends", <IconLink size={16} />, t("Liens de partage"))}
        </nav>

        <nav aria-label={t("Sécurité")} className="flex flex-col gap-0.5">
          {label(t("Sécurité"))}
          {nav({ page: "health" }, route.page === "health", <IconPulse size={16} />, t("Santé"), health.issues > 0 ? <span className="badge" title={t("{0} élément(s) à traiter", health.issues)}>{health.issues}</span> : undefined)}
          {session.emergency && nav({ page: "settings", section: "urgence" }, route.page === "settings" && route.section === "urgence", <IconLifebuoy size={16} />, t("Accès d'urgence"))}
          {session.user.is_admin && nav({ page: "admin" }, route.page === "admin", <IconDatabase size={16} />, t("Administration"))}
        </nav>
      </div>

      <div className="flex flex-col gap-2">
        {/* Le compte (ou le coffre local) : un clic mène aux paramètres. */}
        <a
          href={routeHash({ page: "settings", section: "compte" })}
          onClick={(e) => { e.preventDefault(); go({ page: "settings", section: "compte" }); }}
          data-active={route.page === "settings" ? "true" : undefined}
          aria-label={t("Paramètres")}
          className={`flex min-w-0 items-center gap-2.5 rounded-[10px] border p-2 text-left hover:no-underline ${route.page === "settings" ? "border-[var(--c-accent)] bg-[var(--c-sel)]" : "border-[var(--c-border)] bg-[var(--c-surface)] hover:border-[var(--c-border-strong)]"}`}
          title={t("{0} · Paramètres", local ? local.path : session.user.email)}
        >
          <span className="tile h-[30px] w-[30px] rounded-full text-[12px]" style={{ "--tile-h": 238 } as React.CSSProperties}>{personInitials(name)}</span>
          <span className="flex min-w-0 flex-1 flex-col leading-tight">
            <span className="truncate text-[13px] font-medium text-[var(--c-text)]">{name}</span>
            <span className="truncate text-[12px] text-[var(--c-text-muted)]">{local ? t("Coffre local") : t("Compte")} {t("· paramètres")}</span>
          </span>
          <IconSettings size={15} className="shrink-0 text-[var(--c-text-muted)]" />
        </a>
        <div className="flex min-w-0 gap-1.5">
          <button onClick={onLock} className="btn btn-secondary min-w-0 flex-1" title={t("Verrouiller maintenant")}>
            <IconLock size={14} /> {t("Verrouiller")}<span className="flex-1" />{!touch && systemBridge() && <span className="kbd">{t("Ctrl L")}</span>}
          </button>
          <button onClick={onLogout} className="btn btn-secondary btn-icon shrink-0 hover:text-[var(--c-danger-text)]" title={local ? t("Fermer le coffre") : t("Se déconnecter")} aria-label={local ? t("Fermer le coffre") : t("Se déconnecter")}>
            <IconLogout size={15} />
          </button>
        </div>
      </div>
    </div>
  );

  return (
    <>
      {/* Étroit : un bouton en haut ouvre la barre en tiroir. Le titre de la
          page est juste à côté, le bouton ne le répète pas. */}
      <div className="fixed left-2 top-2 z-30 md:hidden">
        <button ref={menuButton} onClick={() => setOpen(true)} className="btn btn-secondary btn-sm btn-icon" aria-label={t("Menu")} title={t("Menu")} aria-expanded={open}>
          <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true"><path d="M2.5 4h11M2.5 8h11M2.5 12h11" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" /></svg>
        </button>
      </div>
      {open && <div className="fixed inset-0 z-30 bg-black/50 md:hidden" onClick={() => setOpen(false)} />}
      {/* Large : la largeur réglée à la poignée (la bordure est la poignée) ;
          étroit : un tiroir de largeur fixe. */}
      <aside
        ref={drawer}
        // Fermé en étroit, il est hors de l'écran : ni focus ni lecteur d'écran.
        inert={narrow && !open}
        aria-label={t("Navigation")}
        style={{ "--sidebar-w": `${width}px` } as React.CSSProperties}
        className={`fixed inset-y-0 left-0 z-40 w-64 border-r border-[var(--c-border)] bg-[var(--c-bg)] transition-transform md:static md:z-auto md:w-[var(--sidebar-w)] md:translate-x-0 md:border-r-0 ${open ? "translate-x-0" : "-translate-x-full"}`}
      >
        {list}
      </aside>

      {creating && <NewVaultDialog ctx={ctx} onClose={closeCreating} />}
    </>
  );
}
