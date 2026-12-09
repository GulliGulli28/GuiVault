import { useCallback, useEffect, useMemo, useRef, useState, type ComponentType } from "react";
import { RepromptProvider } from "./components/Reprompt";
import { api, currentTokens, setSessionLostHandler, setTokens, setTokensChangedHandler, subscribeEvents, supports } from "./lib/api";
import { pullSettings, startSettingsSync, stopSettingsSync } from "./lib/syncedSettings";
import "./lib/settingsSections";
import { clearWebSession, loadLockMinutes, loadWebSession, saveWebSession, saveWebTokens, touchWebSession, webSessionIdle } from "./lib/persist";
import { loadAppLock, LOCK_MESSAGES } from "./lib/appSettings";
import { navigate, routeHash, useRoute, type Route } from "./lib/route";
import { acceptRollback, closeLocal, logout, refresh, rememberLocked, wipe, type SessionState } from "./lib/session";
import { refreshOfflineCopy } from "./lib/offline";
import { LoginScreen } from "./components/LoginScreen";
import { Sidebar } from "./components/Sidebar";
import { VaultPage } from "./components/VaultPage";
import { VaultSettings } from "./components/VaultSettings";
import { SettingsPage } from "./components/SettingsPage";
import { InvitationsPage } from "./components/InvitationsPage";
import { GeneratorPage } from "./components/GeneratorPanel";
import { ToolsPage } from "./components/ToolsPage";
import { TotpPage } from "./components/TotpPage";
import { TagPage } from "./components/TagPage";
import { TrashPage } from "./components/TrashPage";
import { clearSearchCache, SearchPalette } from "./components/SearchPalette";
import { RollbackBanner } from "./components/RollbackBanner";
import { EmergencyBanner } from "./components/EmergencySettings";
import { SendView } from "./components/SendView";
import { RelayView } from "./components/RelayView";
import { SendsPage } from "./components/SendsPage";
import { AdminPage } from "./components/AdminPage";
import { HealthPage } from "./components/HealthPage";
import { HomePage } from "./components/HomePage";
import { MobileMenu } from "./components/MobileMenu";
import { MobilePager } from "./components/MobilePager";
import { MobileNav, mobileTabs, rememberVault, tabOf } from "./components/MobileNav";
import { NARROW, useMediaQuery } from "./hooks/useMediaQuery";
import { clearAllItems } from "./lib/allItems";
import { AutoTypeHost } from "./components/AutoType";
import { autofillBridge, autoTypeBridge, bubbleBridge, otpauthBridge, screenBridge, sshAgentBridge, systemBridge, updaterBridge } from "./lib/platform";
import { loadSecureScreen } from "./lib/appSettings";
import { AutofillFeeder, AutofillSaveHost } from "./components/AutofillSetting";
import { OtpauthHost } from "./components/OtpauthHost";
import { SshAgentFeeder, SshAgentPrompt } from "./components/SshAgent";
import { Toasts, useToasts } from "./components/ui";
import { PaneHandle, usePersistedPane } from "./hooks/usePersistedPane";
import { locale, t, useLanguage } from "./lib/i18n";

/** Ce que chaque page reçoit : la session, et de quoi la recharger, notifier,
 * signaler une erreur. */
/** Les pages d'un onglet mobile (`MobileNav`). */
const TAB_PAGES = new Set<Route["page"]>(["home", "vault", "totp", "health", "generator", "more"]);

/** Ce qui fait « une autre page » pour l'animation : pas l'élément ouvert
 * dans un vault (sinon le vault se rechargerait). */
function pageKey(r: Route): string {
  return r.page === "vault" ? `vault:${r.id}` : routeHash(r);
}

/** Mobile : une page d'onglet (0), ou une page ouverte depuis elle — elle
 * s'empile par-dessus (`MobilePager`). */
function routeDepth(r: Route): number {
  return TAB_PAGES.has(r.page) ? 0 : 1;
}

export interface PageContext {
  session: SessionState;
  /** Recharge vaults et invitations (`/sync`) et redessine. */
  reload: () => Promise<void>;
  notify: (m: string) => void;
  error: (m: string) => void;
  /** Incrémenté quand le serveur signale qu'un vault a changé (SSE) — la
   * page du vault recharge ses items. */
  vaultTicks: Record<string, number>;
  /** La recherche globale (Ctrl K) ; en mobile, plein écran. */
  search: () => void;
  /** Verrouiller à la main. */
  lock: () => void;
}

/** `Welcome` : l'écran sans session — la connexion au serveur qui sert la
 * page, ou, dans l'application, l'accueil qui choisit un serveur ou un
 * coffre local (`web/app`). */
export default function App({ Welcome = LoginScreen }: { Welcome?: ComponentType<{ onSession: (s: SessionState) => void }> }) {
  // La langue change : l'arbre sous `App` est redessiné de neuf (clé), la
  // session et les notifications, ici, restent.
  const lang = useLanguage();
  // La session de l'onglet d'avant rechargement, si le délai d'inactivité
  // ne l'a pas effacée — sinon on repart de la connexion, en le disant.
  const restored = useRef(loadWebSession());
  const [session, setSession] = useState<SessionState | null>(() => (restored.current !== null && restored.current !== "expired" ? restored.current.state : null));
  const [vaultTicks, setVaultTicks] = useState<Record<string, number>>({});
  const { toasts, notify, error, dismiss, clear: clearToasts } = useToasts();
  const route = useRoute();
  const sessionRef = useRef(session);
  sessionRef.current = session;
  const [booting, setBooting] = useState(restored.current !== null && restored.current !== "expired");

  const reload = useCallback(async () => {
    const s = sessionRef.current;
    if (!s || s.offline) return;
    try {
      const warnings = await refresh(s);
      warnings.forEach(error);
      setSession({ ...s });
      if (currentTokens()) saveWebSession(s, currentTokens()!);
      // La copie hors ligne, si elle est activée sur cet appareil, suit.
      void refreshOfflineCopy(s).catch(() => {});
    } catch (e) {
      error(e instanceof Error ? e.message : String(e));
    }
  }, [error]);

  // L'application : une mise à jour publiée se signale une fois, peu après
  // le démarrage ; s'il n'y a pas de réseau, rien.
  useEffect(() => {
    const updater = updaterBridge();
    if (!updater) return;
    const timer = setTimeout(() => {
      updater.check().then(({ update }) => {
        if (update) notify(t("Mise à jour disponible : {0} — {1}.", update.version, updater.external ? t("Réglages") : t("Paramètres › Application")));
      }).catch(() => {});
    }, 8000);
    return () => clearTimeout(timer);
  }, [notify]);

  // Android : l'écran se cache aux captures tant qu'un coffre est ouvert.
  const sessionOpen = session !== null;
  useEffect(() => {
    screenBridge()?.setSecure(sessionOpen && loadSecureScreen());
  }, [sessionOpen]);

  // Le jeton n'est plus accepté et n'a pas pu être rafraîchi : retour à la
  // connexion, en le disant.
  useEffect(() => {
    setSessionLostHandler(() => {
      if (sessionRef.current) {
        clearWebSession();
        setSession(null);
        clearToasts();
        error(t("Session expirée ou révoquée : reconnectez-vous."));
      }
    });
    return () => setSessionLostHandler(null);
  }, [error, clearToasts]);

  // Reprise après rechargement : les jetons, puis `/sync` pour les
  // invitations et les vaults qui ont bougé entre-temps.
  useEffect(() => {
    const r = restored.current;
    restored.current = null;
    if (r === "expired") {
      error(t("Verrouillé après inactivité : reconnectez-vous."));
      return;
    }
    if (!r) return;
    setTokens(r.tokens);
    void reload().finally(() => setBooting(false));
  }, [reload, error]);

  // La session survit au rechargement (`sessionStorage`), pas à l'onglet ;
  // les jetons qui tournent y sont recopiés, et chaque geste repousse le
  // délai d'inactivité — dépassé, tout est effacé, comme dans l'extension.
  useEffect(() => {
    setTokensChangedHandler((t) => { if (t) saveWebTokens(t); });
    return () => setTokensChangedHandler(null);
  }, []);
  // Verrouiller : effacer la session d'ici (et fermer un coffre local), le
  // dire. Le même geste pour l'inactivité et pour ce que dit le système.
  const lockNow = useCallback((message: string, tone: "error" | "notify" = "error") => {
    const s = sessionRef.current;
    if (!s) return;
    clearWebSession();
    rememberLocked(s);
    if (s.local) void closeLocal();
    wipe(s);
    setSession(null);
    navigate({ page: "home" });
    // Les messages de la session ne la suivent pas sur l'écran verrouillé.
    clearToasts();
    (tone === "error" ? error : notify)(message);
  }, [error, notify, clearToasts]);
  // « Verrouiller » (barre latérale, Ctrl+L dans l'application) : les clés
  // s'effacent, la session du serveur reste ; on rouvre avec le mot de passe.
  const lockByHand = useCallback(() => lockNow(t("Verrouillé."), "notify"), [lockNow]);

  useEffect(() => {
    if (!session) return;
    const touch = () => touchWebSession();
    const events = ["pointerdown", "keydown", "wheel", "touchstart"] as const;
    events.forEach((ev) => window.addEventListener(ev, touch, { passive: true }));
    const timer = setInterval(() => {
      void (async () => {
        let idle = webSessionIdle();
        // L'application peut compter l'inactivité sur tout l'ordinateur.
        const sys = systemBridge();
        const minutes = loadLockMinutes();
        if (sys && minutes > 0 && loadAppLock().idleScope === "system") {
          const ms = await sys.idleMs();
          if (ms !== null) idle = ms > minutes * 60_000;
        }
        if (idle && sessionRef.current) lockNow(t("Verrouillé après inactivité : reconnectez-vous."));
      })();
    }, 15_000);
    return () => {
      events.forEach((ev) => window.removeEventListener(ev, touch));
      clearInterval(timer);
    };
    // `session` identity only matters for connect/disconnect.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [session !== null, lockNow]);

  // Le système demande de verrouiller (session Windows, veille, réduction).
  useEffect(() => {
    const sys = systemBridge();
    if (!session || !sys) return;
    return sys.onLock((reason) => lockNow(LOCK_MESSAGES[reason]));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [session !== null, lockNow]);

  // Les réglages synchronisés : relus à la connexion, envoyés quand ils
  // changent ici (`syncedSettings.ts`).
  useEffect(() => {
    const s = sessionRef.current;
    if (!s || s.offline) return;
    void startSettingsSync(s.account.userKey);
    return () => stopSettingsSync();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [session !== null]);

  // Flux d'événements : un vault modifié ailleurs, une invitation reçue,
  // des réglages changés sur un autre appareil.
  useEffect(() => {
    if (!session || session.offline) return;
    const sub = subscribeEvents((ev) => {
      if (ev.type === "settings_changed") {
        void pullSettings();
      } else if (ev.type === "vault_changed") {
        // `/sync` d'abord : une rotation de clé change la clé du vault, et
        // la page doit relire les items avec la nouvelle, pas l'ancienne.
        void reload().finally(() => setVaultTicks((t) => ({ ...t, [ev.vault_id]: (t[ev.vault_id] ?? 0) + 1 })));
      } else {
        void reload();
        if (ev.type === "invitation_received") notify(t("Nouvelle invitation reçue."));
      }
    });
    return () => sub.stop();
    // `session` identity only matters for connect/disconnect, not on every reload.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [session !== null, reload, notify]);

  const onLogout = useCallback(async () => {
    const s = sessionRef.current;
    try {
      await logout();
    } catch {
      // Le serveur ne répond plus ? La session locale s'efface quand même.
    }
    clearWebSession();
    rememberLocked(null);
    // Se déconnecter, fermer le coffre : le remplissage l'oublie aussi.
    void autofillBridge()?.forget().catch(() => {});
    if (s) wipe(s);
    setSession(null);
    navigate({ page: "home" });
    clearToasts();
  }, [clearToasts]);

  // La recherche globale : Ctrl+K (Cmd+K), partout, même dans un champ.
  const [search, setSearch] = useState(false);
  // Stable : `useModalSurface` rend le focus à l'ouvreur quand `onClose`
  // change, ce qu'une fonction recréée à chaque rendu ferait sans cesse.
  const closeSearch = useCallback(() => setSearch(false), []);
  const openSearch = useCallback(() => setSearch(true), []);
  useEffect(() => {
    if (!session) {
      setSearch(false);
      clearSearchCache();
      clearAllItems();
      return;
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setSearch((s) => !s);
      }
      // Dans le navigateur, Ctrl+L est la barre d'adresse : seulement l'app.
      if (systemBridge() && (e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "l") {
        e.preventDefault();
        lockByHand();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
    // `session` identity only matters for connect/disconnect.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [session !== null, lockByHand]);

  // La barre latérale se redimensionne à la souris, comme dans Guiterm.
  const sidebar = usePersistedPane("sidebar", { initial: 256, min: 200, max: 480, axis: "horizontal", mode: "px" });
  // La bulle d'Android (s'il y en a une) suit l'état du coffre : grise une
  // fois verrouillé, sans jamais rien montrer d'autre que le logo.
  const unlocked = session !== null;
  useEffect(() => { void bubbleBridge()?.setLocked(!unlocked).catch(() => {}); }, [unlocked]);
  // Le remplissage d'Android : verrouillé, plus rien en clair dans son index.
  useEffect(() => { if (!unlocked) void autofillBridge()?.clear().catch(() => {}); }, [unlocked]);
  // Mobile : la barre d'onglets du bas remplace la barre latérale.
  const narrow = useMediaQuery(NARROW);
  const vaultRoute = route.page === "vault" ? route.id : null;
  useEffect(() => { if (vaultRoute) rememberVault(vaultRoute); }, [vaultRoute]);

  // Le serveur écrit ses e-mails dans la langue de l'interface : il la
  // reçoit à l'ouverture de la session et à chaque changement (pas un coffre
  // local, qui n'en envoie pas ; un serveur plus ancien l'ignore).
  const userId = session && !session.offline ? session.user.id : null;
  useEffect(() => {
    if (userId && supports("setLanguage")) api.setLanguage(lang).catch(() => {});
  }, [userId, lang]);

  const ctx = useMemo<PageContext | null>(() => (session ? { session, reload, notify, error, vaultTicks, search: openSearch, lock: lockByHand } : null), [session, reload, notify, error, vaultTicks, openSearch, lockByHand]);
  // Mobile : les onglets, dans l'ordre de la barre, pour glisser de l'un à
  // l'autre.
  const pagerTabs = useMemo(() => (ctx ? mobileTabs(ctx).flatMap((t) => (t.route ? [{ key: t.key, route: t.route }] : [])) : []), [ctx]);

  // Un lien de partage s'ouvre sans compte, et hors de l'application.
  if (route.page === "send") {
    return (
      <div className="h-full overflow-y-auto bg-[var(--c-bg)] text-[var(--c-text)]">
        <SendView id={route.id} secret={route.secret} />
      </div>
    );
  }

  // Le relais WebAuthn de l'extension : hors session, comme un lien de
  // partage.
  if (route.page === "relay") {
    return (
      <div className="h-full overflow-y-auto bg-[var(--c-bg)] text-[var(--c-text)]">
        <RelayView request={route.request} />
      </div>
    );
  }

  if (!ctx) {
    return (
      <div key={lang} className="app-root h-full overflow-y-auto bg-[var(--c-bg)] text-[var(--c-text)]">
        <Welcome onSession={(s) => { const t = currentTokens(); if (t) saveWebSession(s, t); setSession(s); navigate({ page: "home" }); if (!s.offline) void refreshOfflineCopy(s).catch(() => {}); }} />
        <Toasts toasts={toasts} onDismiss={dismiss} />
      </div>
    );
  }

  const effective = route;

  const renderPage = (r: Route) => {
    if (booting) {
      return <p className="p-6 text-[12.5px] text-[var(--c-text-muted)]">{t("Reprise de la session…")}</p>;
    }
    switch (r.page) {
      case "home":
        return <HomePage ctx={ctx} />;
      case "vault":
        return <VaultPage key={r.id} ctx={ctx} vaultId={r.id} itemId={r.item} create={r.create} />;
      case "vault-settings":
        return <VaultSettings key={r.id} ctx={ctx} vaultId={r.id} />;
      case "settings":
        return <SettingsPage ctx={ctx} section={r.section} />;
      case "more":
        return narrow ? <MobileMenu ctx={ctx} onLock={lockByHand} onLogout={() => void onLogout()} /> : <SettingsPage ctx={ctx} section="apparence" />;
      case "vault-tools":
        return <ToolsPage key={r.id} ctx={ctx} vaultId={r.id} />;
      case "vault-trash":
        return <TrashPage key={r.id} ctx={ctx} vaultId={r.id} />;
      case "invitations":
        return <InvitationsPage ctx={ctx} />;
      case "generator":
        return <GeneratorPage />;
      case "totp":
        return <TotpPage ctx={ctx} />;
      case "tag":
        return <TagPage key={r.tag} ctx={ctx} tag={r.tag} />;
      case "sends":
        return <SendsPage ctx={ctx} />;
      case "health":
        return <HealthPage ctx={ctx} />;
      case "admin":
        return <AdminPage ctx={ctx} />;
      default:
        return <p className="p-6 text-[12.5px] text-[var(--c-text-muted)]">{t("Aucun vault.")}</p>;
    }
  };

  return (
    <RepromptProvider key={lang} session={ctx.session}>
    <div className={`app-root flex h-full w-full overflow-hidden bg-[var(--c-bg)] text-[var(--c-text)] ${narrow ? "flex-col" : ""}`}>
      {!narrow && <Sidebar ctx={ctx} route={effective} onLogout={onLogout} onLock={lockByHand} onSearch={openSearch} width={sidebar.value} />}
      {!narrow && <PaneHandle onMouseDown={sidebar.onMouseDown} />}
      <main className={`flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-[var(--c-bg2)] ${sidebar.isDragging ? "pointer-events-none select-none" : ""}`}>
        {ctx.session.offline && (
          <div role="status" className="shrink-0 px-4 pt-3">
            <div className="callout callout-warn flex flex-wrap items-center gap-3 text-[12.5px]">
              <p className="min-w-0 flex-1">
                <span className="font-medium">{t("Hors ligne")}</span> {t("— la copie de cet appareil, mise à jour le")} {new Date(ctx.session.offline.savedAt).toLocaleString(locale(), { dateStyle: "short", timeStyle: "short" })}{t(". Lecture seule : ce qui a changé depuis sur le serveur n'y est pas.")}
              </p>
              <button onClick={() => void onLogout()} className="btn btn-secondary btn-sm">{t("Se reconnecter")}</button>
            </div>
          </div>
        )}
        {ctx.session.travelMode && (
          <div role="status" className="shrink-0 px-4 pt-3">
            <div className="callout callout-warn flex flex-wrap items-center gap-3 text-[12.5px]">
              <p className="min-w-0 flex-1"><span className="font-medium">{t("Mode voyage")}</span> {t("— seuls les vaults sûrs en voyage sont sur vos appareils.")}</p>
              <button onClick={() => navigate({ page: "settings", section: "securite" })} className="btn btn-secondary btn-sm">{t("Réglages")}</button>
            </div>
          </div>
        )}
        <RollbackBanner rollbacks={ctx.session.rollbacks} onAccept={(id) => { acceptRollback(ctx.session, id); setSession({ ...ctx.session }); }} />
        {route.page !== "settings" && <EmergencyBanner grants={ctx.session.emergency?.granted_by_me ?? []} onOpen={() => navigate({ page: "settings", section: "urgence" })} />}
        {/* Mobile : les pages glissent comme dans une application native
            (`MobilePager`) ; la clé ne change pas d'un élément à l'autre
            d'un même vault. */}
        {narrow ? (
          <MobilePager route={effective} pageKey={pageKey} render={renderPage} tabs={pagerTabs} tabKey={tabOf} depth={routeDepth} />
        ) : (
          <div key={pageKey(effective)} className="flex min-h-0 flex-1 flex-col">{renderPage(effective)}</div>
        )}
      </main>
      {narrow && <MobileNav ctx={ctx} route={effective} />}
      {search && <SearchPalette ctx={ctx} onClose={closeSearch} />}
      {autoTypeBridge() && <AutoTypeHost ctx={ctx} />}
      {autofillBridge() && <AutofillFeeder ctx={ctx} />}
      {autofillBridge() && <AutofillSaveHost ctx={ctx} />}
      {otpauthBridge() && <OtpauthHost ctx={ctx} />}
      {sshAgentBridge() && <SshAgentFeeder ctx={ctx} />}
      {sshAgentBridge() && <SshAgentPrompt />}
      <Toasts toasts={toasts} onDismiss={dismiss} />
    </div>
    </RepromptProvider>
  );
}
